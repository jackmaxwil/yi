//! A running debug adapter: its process, and each connection the debugger holds to it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use yi_types::dap::{Message, RunInTerminal, parse};
use yi_types::debug::{AcpDebugChanged, DebugAsk, DebugRole};

use super::launch::{Adapter, Plan, Refused, Speaks};
use super::protocol::read_frame;

/// Requests queued for one connection before it is given up as not reading.
const OUT_QUEUE: usize = 256;
/// The bytes macOS gives a socket's path, its end included; Linux gives four more.
const SOCKET_PATH: usize = 104;
/// What `js-debug`'s server prints once it takes connections.
const LISTENING: &str = "Debug server listening at ";

/// Invariant: a server that reads no stdin would outlive a killed Yi, so this shell holds the pipe
/// and takes its whole group down, the program with it, when the pipe ends.
const GUARD: &str =
    r#"exec 3>&1 >/dev/null; "$@" >&3 2>&3 </dev/null & exec 3>&-; read -r _; kill -9 0"#;

/// What reaches the debugger's one thread.
pub(super) enum Input {
    Ask {
        ask: DebugAsk,
        /// Where a run at one line stops, for [`super::Debug::command`].
        stop: Option<(String, u64)>,
        reply: SyncSender<AcpDebugChanged>,
    },
    Planned {
        run: u32,
        plan: Result<Box<Plan>, Refused>,
    },
    Said {
        run: u32,
        role: DebugRole,
        text: String,
    },
    Listening {
        run: u32,
    },
    Message {
        conn: u32,
        message: Message,
    },
    Ended {
        conn: u32,
        why: String,
    },
    Gone,
}

/// A running adapter. Dropping it kills the adapter's whole group.
pub(super) struct Process {
    child: Child,
    /// Held so a [`GUARD`]ed server lives as long as this does.
    _guard: Option<ChildStdin>,
    socket: Option<PathBuf>,
    group: Option<Pid>,
}

impl Process {
    /// Starts `adapter`; one that speaks over its own stdio is connected as `conn` at once, and a
    /// server says [`Input::Listening`] when [`Self::connect`] may be called.
    pub(super) fn start(
        adapter: &Adapter,
        home: &Path,
        (run, conn): (u32, u32),
        inputs: &SyncSender<Input>,
    ) -> io::Result<(Self, Option<Conn>)> {
        let (program, args) = adapter.argv.split_first().ok_or(io::ErrorKind::NotFound)?;
        let mut command = match adapter.speaks {
            Speaks::Stdio => yi_tools::keyless_command(program),
            Speaks::Socket => yi_tools::keyless_command("/bin/sh"),
        };
        let socket = match adapter.speaks {
            Speaks::Stdio => None,
            Speaks::Socket => Some(socket_at(home, run)?),
        };
        if let Some(socket) = &socket {
            command.args(["-c", GUARD, "sh", program]);
            command.args(args).arg(socket);
        } else {
            command.args(args);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let mut child = command.spawn()?;
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let mut process = Self {
            child,
            _guard: None,
            socket,
            group,
        };
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err(io::Error::other("the adapter has no stdio"));
        };
        if process.socket.is_none() {
            let link = Conn::over(stdout, stdin, conn, inputs.clone());
            return Ok((process, Some(link)));
        }
        process._guard = Some(stdin);
        let inputs = inputs.clone();
        thread::spawn(move || listen(stdout, (run, conn), &inputs));
        Ok((process, None))
    }

    /// One more connection to a listening server.
    pub(super) fn connect(&self, conn: u32, inputs: &SyncSender<Input>) -> io::Result<Conn> {
        let at = (self.socket.as_ref())
            .ok_or_else(|| io::Error::other("this debugger takes one connection"))?;
        let stream = UnixStream::connect(at)?;
        let read = stream.try_clone()?;
        Ok(Conn::over(read, stream, conn, inputs.clone()))
    }

    /// Runs a program the adapter asked the client to run, in the adapter's own group so it ends
    /// with it; its output comes back as [`Input::Said`].
    pub(super) fn run(
        &self,
        ask: &RunInTerminal,
        run: u32,
        inputs: &SyncSender<Input>,
    ) -> Result<u32, String> {
        let (program, args) = ask.args.split_first().ok_or("no program was named")?;
        let mut command = yi_tools::keyless_command(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !ask.cwd.is_empty() {
            command.current_dir(&ask.cwd);
        }
        for (name, value) in &ask.env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command.process_group(Pid::as_raw(self.group));
        let mut child = command
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
        let pid = child.id();
        let (out, err) = (child.stdout.take(), child.stderr.take());
        if let (Some(out), Some(err)) = (out, err) {
            let (said, inputs) = (inputs.clone(), inputs.clone());
            thread::spawn(move || say_lines(out, run, &DebugRole::Output, &said));
            thread::spawn(move || say_lines(err, run, &DebugRole::Error, &inputs));
        }
        thread::spawn(move || child.wait());
        Ok(pid)
    }

    /// Lets an adapter that is attached to someone else's program let go of it before it is killed.
    pub(super) fn leave(&mut self, grace: Duration) {
        let until = Instant::now().checked_add(grace);
        while matches!(self.child.try_wait(), Ok(None))
            && until.is_some_and(|until| Instant::now() < until)
        {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            let _already_gone = kill_process_group(group, Signal::Kill);
        }
        let _already_gone = self.child.kill();
        let _reaped = self.child.wait();
        if let Some(socket) = &self.socket {
            let _never_bound = std::fs::remove_file(socket);
        }
    }
}

/// A name of its own for each run, in a folder only this user can enter.
fn socket_at(home: &Path, run: u32) -> io::Result<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("{}-{run}-{n}.sock", std::process::id());
    let folder = home.join(".yi/debug");
    let socket = folder.join(name);
    if socket.as_os_str().len() >= SOCKET_PATH {
        return Err(io::Error::other(format!(
            "{} is too long a path for a socket",
            socket.display()
        )));
    }
    yi_session::create_owner_only_dir(&folder)?;
    Ok(socket)
}

/// Reads a server's output until it listens, then to its end, so it never blocks on a full pipe.
fn listen(stdout: ChildStdout, (run, conn): (u32, u32), inputs: &SyncSender<Input>) {
    let mut reader = BufReader::new(stdout);
    let (mut line, mut said, mut up) = (Vec::new(), String::new(), false);
    loop {
        line.clear();
        // Bounded, so one endless line is read in pieces and not held whole.
        let read = reader.by_ref().take(8 << 10).read_until(b'\n', &mut line);
        if !read.is_ok_and(|read| read > 0) {
            break;
        }
        if up {
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        up = text.starts_with(LISTENING);
        if up && inputs.send(Input::Listening { run }).is_err() {
            return;
        }
        if !up && !text.trim().is_empty() {
            said = text.trim().to_owned();
        }
    }
    let why = match said.is_empty() || up {
        true => "the debugger closed its output".to_owned(),
        false => format!("the debugger could not start: {said}"),
    };
    let _debugger_gone = inputs.send(Input::Ended { conn, why });
}

fn say_lines(pipe: impl Read, run: u32, role: &DebugRole, inputs: &SyncSender<Input>) {
    for line in BufReader::new(pipe).split(b'\n') {
        let Ok(line) = line else { return };
        let text = String::from_utf8_lossy(&line).into_owned();
        let role = role.clone();
        if inputs.send(Input::Said { run, role, text }).is_err() {
            return;
        }
    }
}

/// One session's messages with the adapter: its own stdio, or one connection to a server.
pub(super) struct Conn {
    pub(super) writer: SyncSender<Vec<u8>>,
}

impl Conn {
    fn over(
        read: impl Read + Send + 'static,
        mut write: impl Write + Send + 'static,
        conn: u32,
        inputs: SyncSender<Input>,
    ) -> Self {
        let (writer, frames) = sync_channel::<Vec<u8>>(OUT_QUEUE);
        thread::spawn(move || {
            for bytes in frames {
                if write
                    .write_all(&bytes)
                    .and_then(|()| write.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        thread::spawn(move || {
            let mut reader = BufReader::new(read);
            loop {
                let input = match read_frame(&mut reader) {
                    Ok(bytes) => match parse(&bytes) {
                        Some(message) => Input::Message { conn, message },
                        None => continue,
                    },
                    Err(why) => {
                        let why = why.to_string();
                        let _debugger_gone = inputs.send(Input::Ended { conn, why });
                        return;
                    }
                };
                if inputs.send(input).is_err() {
                    return;
                }
            }
        });
        Self { writer }
    }
}
