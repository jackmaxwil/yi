//! The file this process started from, whether the file now at that path is another one, and
//! this process replaced in place by that file.

use std::ffi::OsStr;
use std::io::BufRead;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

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

static RELAUNCH: AtomicBool = AtomicBool::new(false);

pub fn ask_relaunch() {
    RELAUNCH.store(true, Ordering::SeqCst);
}

pub fn relaunch_if_stale() -> bool {
    let stale = boot().stale().is_some();
    if stale {
        ask_relaunch();
    }
    stale
}

pub fn relaunch_asked() -> bool {
    RELAUNCH.load(Ordering::SeqCst)
}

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

/// Runs `<path> update`, handing each line it prints, stdout and stderr as one stream, to `said`
/// as it comes.
pub fn update(path: &Path, mut said: impl FnMut(String)) -> std::io::Result<ExitStatus> {
    let (lines, into) = std::io::pipe()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "`yi update` is this program's own verb, run as a child so its lines can be relayed"
    )]
    let mut child = std::process::Command::new(path)
        .arg("update")
        .stdin(Stdio::null())
        .stdout(into.try_clone()?)
        .stderr(into)
        .spawn()?;
    for line in std::io::BufReader::new(lines).lines().map_while(Result::ok) {
        said(line);
    }
    child.wait()
}
