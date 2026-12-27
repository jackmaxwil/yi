//! A running debug adapter: its process, and each connection the debugger holds to it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

use rustix::process::{Pid, Signal, kill_process, kill_process_group, test_kill_process};
use yi_types::dap::{Message, parse};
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
    /// When it was started, in ms.
    began: u64,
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
        // Away from the project, whose own files an adapter in Python would import for its own.
        command
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let began = yi_session::now_ms();
        let mut child = command.spawn()?;
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        if let Some(stderr) = child.stderr.take() {
            let said = inputs.clone();
            thread::spawn(move || say_lines(stderr, run, &said));
        }
        let mut process = Self {
            child,
            _guard: None,
            socket,
            group,
            began,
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

    /// The program that has the number `pid`, and whether this adapter or a child of it started it.
    /// Invariant: a debugger is the parent of what it attached to as well, so that one is older.
    pub(super) fn named(&self, pid: u64) -> Option<Named> {
        let program = Program::of(pid);
        if program.is_none() && !runs(pid) {
            return None;
        }
        let number = u32::try_from(pid).ok()?;
        let below = yi_tools::descendants(self.child.id()).unwrap_or_default();
        let new = born(pid).is_some_and(|(_, age)| latest(age, yi_session::now_ms()) >= self.began);
        Some(Named {
            program,
            pid,
            ours: new && below.contains(&number),
        })
    }

    /// One more connection to a listening server.
    pub(super) fn connect(&self, conn: u32, inputs: &SyncSender<Input>) -> io::Result<Conn> {
        let at = (self.socket.as_ref())
            .ok_or_else(|| io::Error::other("this debugger takes one connection"))?;
        let stream = UnixStream::connect(at)?;
        let read = stream.try_clone()?;
        Ok(Conn::over(read, stream, conn, inputs.clone()))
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

/// Reads the next line, one that never ends in pieces; false at the end.
fn piece(reader: &mut impl BufRead, line: &mut Vec<u8>) -> bool {
    line.clear();
    let read = reader.by_ref().take(8 << 10).read_until(b'\n', line);
    read.is_ok_and(|read| read > 0)
}

/// Reads a server's output until it listens, then to its end, so it never blocks on a full pipe.
fn listen(stdout: ChildStdout, (run, conn): (u32, u32), inputs: &SyncSender<Input>) {
    let mut reader = BufReader::new(stdout);
    let (mut line, mut said, mut up) = (Vec::new(), String::new(), false);
    while piece(&mut reader, &mut line) {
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

/// What an adapter writes beside its messages, which is how one that dies at once says why.
fn say_lines(pipe: impl Read, run: u32, inputs: &SyncSender<Input>) {
    let (mut reader, mut line) = (BufReader::new(pipe), Vec::new());
    while piece(&mut reader, &mut line) {
        let text = String::from_utf8_lossy(&line).trim_end().to_owned();
        let role = DebugRole::Error;
        if inputs.send(Input::Said { run, role, text }).is_err() {
            return;
        }
    }
}

/// The program an adapter says it runs. It may lead a group of its own, which the end of the
/// adapter's does not reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Program {
    pid: Pid,
    /// When it started, so a number given to another program since is let be.
    began: String,
}

/// One word `ps` has of a program, unless there is no such program.
fn told(what: &str, pid: u64) -> Option<String> {
    let mut ps = yi_tools::keyless_command("ps");
    ps.args(["-o", what, "-p", &pid.to_string()]);
    let said = String::from_utf8(ps.output().ok()?.stdout).ok()?;
    (!said.trim().is_empty()).then_some(said)
}

/// Whether any program has the number `pid`, asked of the system itself since `ps` may fail.
fn runs(pid: u64) -> bool {
    let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
    pid.is_some_and(|pid| test_kill_process(pid) != Err(rustix::io::Errno::SRCH))
}

/// When the program `pid` started, as the system words it, and its age in whole seconds.
/// Invariant: a small Linux image has no `ps`, and its clock being set moves what `ps` says.
#[cfg(target_os = "linux")]
fn born(pid: u64) -> Option<(String, u64)> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    stat_born(&stat, &std::fs::read_to_string("/proc/uptime").ok()?)
}

/// The start and the age that `/proc/<pid>/stat` and `/proc/uptime` tell of.
/// Invariant: Linux cuts a program's name at 15 bytes, which can be inside a letter.
#[cfg(any(test, target_os = "linux"))]
fn stat_born(stat: &[u8], up: &str) -> Option<(String, u64)> {
    let stat = String::from_utf8_lossy(stat);
    let began = stat.rsplit_once(") ")?.1.split(' ').nth(19)?;
    // Both are in hundredths of a second since the system started.
    let up: u64 = up.split(' ').next()?.replace('.', "").parse().ok()?;
    let age = up.saturating_sub(began.parse().ok()?) / 100;
    Some((began.to_owned(), age))
}

#[cfg(not(target_os = "linux"))]
fn born(pid: u64) -> Option<(String, u64)> {
    let said = told("etime=,lstart=", pid)?;
    let (age, began) = said.trim().split_once(' ')?;
    Some((began.trim().to_owned(), seconds(age)?))
}

/// When the program `pid` started, in ms and at the earliest: its age is in whole seconds.
pub(super) fn started(pid: u32) -> Option<u64> {
    let now = yi_session::now_ms();
    let (_, age) = born(u64::from(pid))?;
    Some(now.saturating_sub(age.saturating_add(1).saturating_mul(1000)))
}

/// The latest a program can have started that had the age `age` at `now`, in ms.
/// Invariant: `ps` takes whole seconds from whole seconds, so the age may be one too many.
fn latest(age: u64, now: u64) -> u64 {
    now.saturating_add(1000)
        .saturating_sub(age.saturating_mul(1000))
}

/// The file the program `pid` was loaded from, when the system names it whole.
pub(super) fn loaded(pid: u32) -> Option<std::fs::Metadata> {
    let named = || {
        let path = told("comm=", u64::from(pid))?;
        let path = Path::new(path.trim_end_matches('\n'));
        path.is_absolute().then(|| path.metadata().ok())?
    };
    let linked = std::fs::metadata(format!("/proc/{pid}/exe"));
    linked.ok().or_else(named)
}

/// `[[days-]hours:]minutes:seconds`.
#[cfg(any(test, not(target_os = "linux")))]
fn seconds(age: &str) -> Option<u64> {
    let (days, clock) = age.trim().split_once('-').unwrap_or(("0", age.trim()));
    let clock = clock.split(':').try_fold(0_u64, |held, part| {
        held.checked_mul(60)?.checked_add(part.parse().ok()?)
    });
    let days: u64 = days.parse().ok()?;
    days.checked_mul(86_400)?.checked_add(clock?)
}

impl Program {
    pub(super) fn of(pid: u64) -> Option<Self> {
        let (began, _) = born(pid)?;
        let pid = Pid::from_raw(i32::try_from(pid).ok()?)?;
        Some(Self { pid, began })
    }

    /// Ends the program and what it started in its group. What it left there keeps the group's
    /// number from every other program, so one that is gone has a group of its own or none.
    pub(super) fn end(&self) {
        let pid = u64::try_from(self.pid.as_raw_nonzero().get());
        let now = pid.ok().and_then(Self::of);
        if now.as_ref().is_none_or(|now| now == self) {
            let _not_a_leader = kill_process_group(self.pid, Signal::Kill);
        }
        if now.as_ref() == Some(self) {
            let _already_gone = kill_process(self.pid, Signal::Kill);
        }
    }
}

/// The program an adapter says it runs, which is ended with the session only if it is the adapter's.
pub(super) struct Named {
    /// None where the system did not say, and then it is not known to be the adapter's.
    program: Option<Program>,
    pid: u64,
    ours: bool,
}

impl Named {
    /// Ends the program, or says that it was left running. Incident: replaying a recorded session
    /// ended whichever process had been given the recorded number since.
    pub(super) fn end(&self) -> Option<String> {
        let (was, pid) = (self.program.as_ref(), self.pid);
        if let Some(program) = was.filter(|_| self.ours) {
            program.end();
            return None;
        }
        let left = match (was, &Program::of(pid)) {
            (Some(was), Some(now)) => was == now,
            _ => runs(pid),
        };
        left.then(|| {
            format!(
                "the debugger named process {pid}, which it is not known to have started: it was left running"
            )
        })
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

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    use super::{Pid, Process, latest};

    /// Dies with a program older than its debugger taken for one it started: a debugger is the
    /// parent of a program it attached to.
    #[test]
    fn a_child_older_than_the_adapter_is_not_the_adapters() -> Result<(), Box<dyn Error>> {
        let mut adapter = yi_tools::command("sh");
        adapter.args(["-c", "sleep 600 & echo $!; wait"]);
        let began = yi_session::now_ms();
        let mut child = adapter.process_group(0).stdout(Stdio::piped()).spawn()?;
        let mut pid = String::new();
        let said = child.stdout.take().ok_or("no output")?;
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        let mut adapter = Process {
            child,
            _guard: None,
            socket: None,
            group,
            began,
        };
        BufReader::new(said).read_line(&mut pid)?;
        let pid = pid.trim().parse()?;
        assert!(adapter.named(pid).ok_or("no program")?.ours);
        // Started at 10.9 s and asked for at 11.1 s, `ps` says that one second has gone by.
        assert!(latest(1, 11_100) >= 10_900);
        adapter.began = began + 60_000;
        assert!(!adapter.named(pid).ok_or("no program")?.ours);
        Ok(())
    }

    /// Dies on a system where neither a program's start nor its age is read, so that whose it is
    /// stays unknown and it is left running.
    #[test]
    fn a_process_has_one_start_and_an_age() -> Result<(), Box<dyn Error>> {
        let pid = u64::from(std::process::id());
        let (began, age) = super::born(pid).ok_or("nothing is known of this process")?;
        assert!(age < 3600, "{age}");
        assert_eq!(super::born(pid).ok_or("no longer known")?.0, began);
        assert_eq!(super::born(u64::from(u32::MAX)), None);
        Ok(())
    }

    /// Dies with a program Linux cut the name of inside a letter, at its 15th byte, or one with a
    /// name like the fields after it, that nothing is known of and so is left running.
    #[test]
    fn a_start_is_read_past_any_name() {
        let after = "S 1 77 77 0 -1 4194560 9 0 0 0 3 1 0 0 20 0 1 0 4200 9 9 1";
        for name in [
            b"python3".as_slice(),
            b"a) S 1 (b) R (\xc3\xa9",
            b"\xe6\x97\xa5\xe6\x97\xa5\xe6\x97\xa5\xe6\x97\xa5ab\xe6",
        ] {
            let stat = [b"77 (".as_slice(), name, b") ", after.as_bytes()].concat();
            let born = super::stat_born(&stat, "142.07 9.31\n");
            assert_eq!(born, Some(("4200".to_owned(), 100)), "{name:?}");
        }
    }

    /// Dies with a program that runs for days taken for a new one.
    #[test]
    fn an_age_is_read_with_its_hours_and_its_days() {
        for (age, seconds) in [
            ("00:07\n", Some(7)),
            (" 01:02:03", Some(3_723)),
            ("10-00:00:01", Some(864_001)),
            ("-", None),
        ] {
            assert_eq!(super::seconds(age), seconds, "{age:?}");
        }
    }
}
