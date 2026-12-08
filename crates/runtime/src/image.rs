//! The file this process started from, whether the file now at that path is another one, and
//! this process replaced in place by that file.

use std::ffi::OsStr;
use std::io::BufRead;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
    })
}

/// Invariant: read once, by the first [`boot`] at start; on Linux `current_exe` of a replaced file
/// names a deleted one, and on macOS the new file, so neither may be asked again.
pub struct Image {
    pub path: PathBuf,
    pub started: Option<Stamp>,
}

impl Image {
    /// The file now at the image's path, when it is not the one this process started from.
    pub fn stale(&self) -> Option<Stamp> {
        let now = stamp(&self.path)?;
        (Some(now) != self.started).then_some(now)
    }
}

pub fn boot() -> &'static Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE.get_or_init(|| {
        let path = std::env::current_exe().unwrap_or_default();
        Image {
            started: stamp(&path),
            path,
        }
    })
}

/// Past this a file asked for `--version` is killed and counted as one that does not start.
pub const VERSION_WITHIN: Duration = Duration::from_secs(10);

/// Runs `<path> --version`: its first line, or why the file does not start.
pub fn version(path: &Path) -> Result<String, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a replaced file of this program is probed before anything runs it"
    )]
    let mut child = std::process::Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let deadline = Instant::now() + VERSION_WITHIN;
    while child
        .try_wait()
        .map_err(|error| error.to_string())?
        .is_none()
    {
        if Instant::now() > deadline {
            let _killed = child.kill();
            let _reaped = child.wait();
            let within = VERSION_WITHIN.as_secs();
            return Err(format!("no answer to --version within {within} s"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        let said = String::from_utf8_lossy(&output.stdout);
        return Ok(said.lines().next().unwrap_or_default().trim().to_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!("--version {}: {}", output.status, said.trim()))
}

/// What `/update` and `/reload` take, said wherever a line asks for something else.
pub const USAGE: &str = "usage: /update [status], /reload [project|all] [--accept-kernel-loss]";
/// Each relayed line in characters, and the lines one run relays; past either a `[…]` row.
pub const UPDATE_LINE_MAX: usize = 400;
pub const UPDATE_LINES_MAX: usize = 200;
/// Past this a running `update` is killed, so a stalled download never holds `/update` open.
pub const UPDATE_MAX: Duration = Duration::from_secs(600);

/// Replaces this process with the file at its image's path; returns only why it could not.
pub fn exec(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> String {
    use std::os::unix::process::CommandExt;
    let path = &boot().path;
    #[expect(
        clippy::disallowed_methods,
        reason = "the exec replaces this process with its own replaced file"
    )]
    let error = std::process::Command::new(path).args(args).exec();
    format!("{}: {error}", path.display())
}

/// How one `update` run ended, and the last lines it printed, for a failure's answer.
pub struct Updated {
    pub status: Result<ExitStatus, String>,
    pub last: Vec<String>,
}

fn capped(line: &[u8]) -> String {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end();
    let total = text.chars().count();
    if total <= UPDATE_LINE_MAX {
        return text.to_owned();
    }
    let kept: String = text.chars().take(UPDATE_LINE_MAX).collect();
    format!(
        "{kept} [… kept {UPDATE_LINE_MAX} of {total} characters; UPDATE_LINE_MAX = {UPDATE_LINE_MAX}; run `yi update` in a shell for the whole line]"
    )
}

/// Runs `<path> update` in its own process group, handing each line it prints, stdout and stderr
/// as one stream, to `said` as it comes; `served` tells it its parent, a server, moves itself.
pub fn update(
    path: &Path,
    served: bool,
    within: Duration,
    mut said: impl FnMut(String),
) -> Updated {
    use std::os::unix::process::CommandExt;
    let failed = |why: String| Updated {
        status: Err(why),
        last: Vec::new(),
    };
    let (lines, into) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(error) => return failed(error.to_string()),
    };
    let (sent, read) = std::sync::mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let (mut reader, mut line) = (std::io::BufReader::new(lines), Vec::new());
        while reader
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            if sent.send(capped(&line)).is_err() {
                return;
            }
            line.clear();
        }
    });
    if let Err(error) = reader {
        return failed(format!("no thread to read its lines: {error}"));
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "`yi update` is this program's own verb, run as a child so its lines can be relayed"
    )]
    let mut command = std::process::Command::new(path);
    command.arg("update").stdin(Stdio::null()).process_group(0);
    if served {
        command.env(yi_types::SERVED_WORKER_VAR, std::process::id().to_string());
    }
    let spawned = into
        .try_clone()
        .and_then(|out| command.stdout(out).stderr(into).spawn());
    drop(command);
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return failed(format!("{}: {error}", path.display())),
    };
    let (deadline, mut seen, mut last) = (Instant::now() + within, 0_usize, Vec::new());
    let mut killed = None;
    while killed.is_none() {
        match read.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => {
                seen = seen.saturating_add(1);
                if seen <= UPDATE_LINES_MAX {
                    said(line.clone());
                }
                last.push(line);
                if last.len() > 3 {
                    last.remove(0);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            // `update` runs `plugin sync` as its own child, which only a group kill reaches.
            Err(RecvTimeoutError::Timeout) => {
                let group = i32::try_from(child.id()).ok();
                if let Some(group) = group.and_then(rustix::process::Pid::from_raw) {
                    let kill = rustix::process::Signal::Kill;
                    let _gone = rustix::process::kill_process_group(group, kill);
                }
                killed = Some(format!("killed after {} s (UPDATE_MAX)", within.as_secs()));
            }
        }
    }
    if seen > UPDATE_LINES_MAX {
        said(format!(
            "[… kept {UPDATE_LINES_MAX} of {seen} lines; UPDATE_LINES_MAX = {UPDATE_LINES_MAX}; run `yi update` in a shell for every line]"
        ));
    }
    let status = child.wait().map_err(|error| error.to_string());
    let status = match killed {
        Some(why) => Err(why),
        None => status,
    };
    Updated { status, last }
}
