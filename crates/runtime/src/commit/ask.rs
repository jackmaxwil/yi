//! How the host asks git: what one git answers, what it answers up to a limit, and whether what
//! several answered may be relied on.

use std::cell::Cell;
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::Command;

use yi_tools::HostRefused;

/// Every git reading a person's patch is asked for the same bytes, whatever their config says.
const PLAIN: [&str; 14] = [
    "--literal-pathspecs",
    "-c",
    "core.quotePath=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.interHunkContext=0",
    "-c",
    "apply.ignoreWhitespace=no",
    "--no-optional-locks",
];

thread_local! {
    /// How many questions of this thread git was not let answer.
    static REFUSED: Cell<u64> = const { Cell::new(0) };
}

/// Incident: a git the seal refused read as "not set", and a push went to another remote.
pub(super) fn steady<T>(read: impl FnOnce() -> T) -> Result<T, String> {
    let before = REFUSED.get();
    let answer = read();
    let same = REFUSED.get() == before;
    (same.then_some(answer)).ok_or_else(|| "Git's settings changed just now; try again.".to_owned())
}

pub(super) fn asked(root: &Path, args: &[&str]) -> Option<String> {
    let text = String::from_utf8(git(root, None, args, None).ok()?).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

/// A git of the host's, asked for again when it was refused: what had changed is put back by then,
/// and it may have been another person's folder.
pub(super) fn let_run(git: impl Fn() -> Result<Command, HostRefused>) -> Result<Command, String> {
    git().or_else(|_| git()).map_err(|error| error.to_string())
}

/// One git over `index` (the folder's own when none), `input` a file it reads; its bytes, or what
/// it said. Reading a repository has no deadline: a big one takes as long as it takes.
pub(super) fn git(
    cwd: &Path,
    index: Option<&Path>,
    args: &[impl AsRef<OsStr>],
    input: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut command = asking(cwd, index, args)?;
    match input {
        Some(at) => command.stdin(std::fs::File::open(at).map_err(|error| error.to_string())?),
        None => command.stdin(std::process::Stdio::null()),
    };
    let out = command.output().map_err(|error| error.to_string())?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
}

pub(super) fn asking(
    cwd: &Path,
    index: Option<&Path>,
    args: &[impl AsRef<OsStr>],
) -> Result<Command, String> {
    let mut command = let_run(|| yi_tools::host_command("git", cwd))
        .inspect_err(|_| REFUSED.set(REFUSED.get().saturating_add(1)))?;
    command.current_dir(cwd).args(PLAIN).args(args);
    // Some of what it says is read here, so it says it in English.
    command.env("LC_ALL", "C");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    Ok(command)
}

/// [`git`] read no further than `cap` bytes, and whether that was all it had to print. What it
/// says goes by the file `said`: nobody reads a second pipe while the first fills.
pub(super) fn git_upto(
    (cwd, index): (&Path, &Path),
    args: &[impl AsRef<OsStr>],
    said: &Path,
    cap: usize,
) -> Result<(Vec<u8>, bool), String> {
    let words = |error: std::io::Error| error.to_string();
    let mut command = asking(cwd, Some(index), args)?;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::fs::File::create(said).map_err(words)?)
        .spawn()
        .map_err(words)?;
    let mut out = Vec::new();
    let most = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
    let read = (child.stdout.take()).map(|pipe| pipe.take(most).read_to_end(&mut out));
    let all = out.len() <= cap && matches!(read, Some(Ok(_)));
    if !all {
        let _it_ended_by_itself = child.kill();
    }
    let status = child.wait().map_err(words)?;
    if all && !status.success() {
        let said = std::fs::read(said).unwrap_or_default();
        return Err(String::from_utf8_lossy(&said).trim().to_owned());
    }
    Ok((out, all))
}
