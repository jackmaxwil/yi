//! How the host asks git: what one git answers, what it answers up to a limit, and whether what
//! several answered may be relied on.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use yi_tools::{HostRefused, PutBack, SealBroken};

use super::real;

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
    /// How many questions of this thread git was not let answer, and why the last was not.
    static REFUSED: RefCell<(u64, String)> = const { RefCell::new((0, String::new())) };
    /// Whether [`surely`] asks now.
    static SURELY: Cell<bool> = const { Cell::new(false) };
}

/// Incident: a git the seal refused read as "not set", and a push went to another remote.
pub(crate) fn steady<T>(read: impl FnOnce() -> T) -> Result<T, String> {
    let before = REFUSED.with_borrow(|(n, _)| *n);
    let answer = read();
    REFUSED.with_borrow(|(n, why)| match *n == before {
        true => Ok(answer),
        false => Err(why.clone()),
    })
}

/// [`steady`], its gits asked for again though this repository's own settings were put back too.
/// Invariant: only for a git that runs no program a setting names, such as `rev-parse`.
pub(crate) fn surely<T>(read: impl FnOnce() -> T) -> Result<T, String> {
    let was = SURELY.replace(true);
    let answer = steady(read);
    SURELY.set(was);
    answer
}

pub(super) fn asked(root: &Path, args: &[&str]) -> Option<String> {
    let text = String::from_utf8(git(root, None, args, None).ok()?).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

/// The folder every worktree of the repository `at` is in keeps its settings in. Read from files,
/// since it is asked for when git is not let run.
pub(super) fn common(at: &Path) -> Option<PathBuf> {
    yi_permission::git_dirs(at).pop().map(|dir| real(&dir))
}

/// Whether `path` is a setting of the repository `at` is in, its worktrees' and submodules' too: in
/// its [`common`] folder, or the `.git` file of a worktree that says where that is.
fn is_own(at: &Path, path: &Path) -> bool {
    let (Some(own), Some(dir)) = (common(at), path.parent()) else {
        return false;
    };
    real(dir).starts_with(&own) || path.ends_with(".git") && common(dir) == Some(own)
}

/// How [`own_words`] begins.
pub(super) const OWN: &str = "Git's settings here were changed, by hand or by a program";

/// Which of `put_back` are settings of the repository `at` is in, in a person's words. No other
/// folder is named: it may be another person's.
pub(super) fn own_words(at: &Path, put_back: &[PutBack]) -> Option<String> {
    let mut named: Vec<PutBack> = Vec::new();
    for one in put_back {
        if !named.contains(one) && is_own(at, &one.path) {
            named.push(one.clone());
        }
    }
    (!named.is_empty()).then(|| {
        format!(
            "{OWN}: {}. Yi put back what was there before.",
            yi_tools::put_back_words(&named)
        )
    })
}

/// What `broken` says of the repository `at` is in; none when it is all of other ones.
pub(super) fn own_reason(at: &Path, broken: &SealBroken) -> Option<String> {
    let stuck = (broken.stuck.as_ref()).filter(|path| is_own(at, path));
    (stuck.map(|_| broken.to_string())).or_else(|| own_words(at, &broken.put_back))
}

/// How often a git is asked for while other folders' settings change, a little later each time.
const TRIES: u64 = 10;

/// A git of the host's for the repository `at` is in, asked for again while what the seal put back
/// is all of others. Incident: asked for again after a change here, it ran a stranger's hook.
pub(crate) fn let_run(
    at: &Path,
    git: impl Fn() -> Result<Command, HostRefused>,
) -> Result<Command, String> {
    let mut command = let_run_within(at, git).inspect_err(|why| {
        REFUSED.with_borrow_mut(|(n, last)| {
            *n = n.saturating_add(1);
            last.clone_from(why);
        });
    })?;
    if SURELY.get() {
        // To fetch what a partial clone lacks, git runs `core.sshCommand`; one before 2.45 knows
        // only the second of these.
        command.env("GIT_NO_LAZY_FETCH", "1");
        command.env("GIT_ALLOW_PROTOCOL", "");
    }
    Ok(command)
}

fn let_run_within(
    at: &Path,
    git: impl Fn() -> Result<Command, HostRefused>,
) -> Result<Command, String> {
    let mut why = String::new();
    for n in 0..TRIES {
        std::thread::sleep(Duration::from_millis(n));
        let broken = match git() {
            Err(HostRefused::Sealed(broken)) => broken,
            ran => return ran.map_err(|error| error.to_string()),
        };
        let own = own_reason(at, &broken).filter(|_| !SURELY.get());
        if let Some(own) = own {
            return Err(own);
        }
        why = match (&broken.stuck, broken.put_back.is_empty()) {
            (Some(_), _) => "Git's settings in another folder were changed and cannot be put back, so no git runs. Try again; if it stays so, restart Yi.".to_owned(),
            (None, false) => "Git's settings changed just now; try again.".to_owned(),
            (None, true) => return Err(broken.to_string()),
        };
    }
    Err(why)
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

fn asking(cwd: &Path, index: Option<&Path>, args: &[impl AsRef<OsStr>]) -> Result<Command, String> {
    let words: Vec<&str> = args
        .iter()
        .filter_map(|arg| arg.as_ref().to_str())
        .collect();
    crate::lane::hostgit::settings::allowed(&words)?;
    let mut command = crate::lane::hostgit::host_git(cwd)?;
    command.args(PLAIN);
    crate::lane::hostgit::settings::give(&mut command, args);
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Dies when a question asked again whatever was put back has git fetch an object that a partial
    /// clone lacks, which runs the program its settings name.
    #[test]
    fn a_question_asked_regardless_fetches_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let here = std::env::temp_dir().join(format!("yi-commit-partial-{}", std::process::id()));
        let _left_before = std::fs::remove_dir_all(&here);
        let (far, near) = (here.join("far"), here.join("nähe"));
        std::fs::create_dir_all(far.join("sub"))?;
        std::fs::write(far.join("sub/ä.txt"), "a\n")?;
        let git = |at: &Path, args: &[&str]| crate::lane::hostgit::by_hand(at, args);
        let from = format!("file://{}", far.display());
        let to = near.to_str().ok_or("path")?;
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "a",
        ];
        git(&far, &["init", "-q"])?;
        git(&far, &["config", "uploadpack.allowFilter", "true"])?;
        git(&far, &["add", "."])?;
        git(&far, &commit)?;
        git(
            &here,
            &["clone", "-q", "--filter=blob:none", "--sparse", &from, to],
        )?;
        let blob = git(&near, &["rev-parse", "HEAD:sub/ä.txt"])?;
        let ran = here.join("ran");
        let ssh = format!("touch '{}'; false", ran.display());
        git(&near, &["config", "remote.origin.url", "ssh://nowhere/x"])?;
        git(&near, &["config", "core.sshCommand", &ssh])?;
        let question = [
            "rev-parse",
            "-q",
            "--verify",
            &format!("{}^{{blob}}", blob.trim()),
        ];
        assert_eq!(surely(|| asked(&near, &question)), Ok(None));
        assert!(!ran.exists(), "a program the settings name ran");
        // It is there to be fetched: any other git does.
        assert_eq!(asked(&near, &question), None);
        assert!(ran.exists());
        let set = asking(&near, None, &["config", "yi.x", "1"]).err();
        assert!(set.is_some_and(|said| said.contains("Yi writes the settings")));
        std::fs::remove_dir_all(&here)?;
        Ok(())
    }

    /// Dies when a git is not asked for as often as it is said to be while another folder's settings
    /// change, once more than that, or again after one of this folder's own; or when any word names
    /// the other folder.
    #[test]
    fn a_git_is_asked_for_again_for_others_alone() -> Result<(), Box<dyn std::error::Error>> {
        let here = std::env::temp_dir().join(format!("yi-commit-ask-{}", std::process::id()));
        let _left_before = std::fs::remove_dir_all(&here);
        let (own, other) = (here.join("meine"), here.join("fremde ü"));
        for at in [&own, &other] {
            std::fs::create_dir_all(at)?;
            crate::lane::hostgit::git(at, &["init", "-q"])?;
        }
        let lane = here.join("läne");
        let admin = own.join(".git/worktrees/lane");
        std::fs::create_dir_all(&admin)?;
        std::fs::create_dir_all(&lane)?;
        std::fs::copy(own.join(".git/HEAD"), admin.join("HEAD"))?;
        std::fs::write(admin.join("commondir"), "../..\n")?;
        std::fs::write(lane.join(".git"), format!("gitdir: {}\n", admin.display()))?;
        for at in [&own, &other, &lane] {
            yi_tools::Sandbox::for_workspace(at, &here, None).seal_git_files();
        }
        let asked = Cell::new(0);
        // `file` is changed before each of the first `times` gits.
        let ask = |at: &Path, file: &Path, times: u64| {
            asked.set(0);
            let_run(at, || {
                asked.set(asked.get() + 1);
                if asked.get() <= times {
                    let _the_seal_sees = std::fs::write(file, format!("{}", asked.get()));
                }
                yi_tools::host_command("git", at)
            })
            .map(drop)
        };
        let theirs = other.join(".git/config");
        assert_eq!((ask(&own, &theirs, 9), asked.get()), (Ok(()), 10));
        let changed = Err("Git's settings changed just now; try again.".to_owned());
        assert_eq!((ask(&own, &theirs, 10), asked.get()), (changed, 10));
        for (at, file) in [
            (&own, own.join(".git/config")),
            (&own, admin.join("config.worktree")),
            (&own, lane.join(".git")),
            (&lane, own.join(".git/hooks")),
        ] {
            let _it_is_a_folder = std::fs::remove_dir_all(&file);
            let said = ask(at, &file, 1).err().ok_or("it was asked for again")?;
            assert_eq!(asked.get(), 1);
            assert!(said.contains(&*file.to_string_lossy()), "{said}");
        }
        // One of each at once: this folder's is told, the other's is not.
        std::fs::write(&theirs, "both")?;
        let said = ask(&own, &own.join(".git/config"), 1).err();
        let said = said.ok_or("it was asked for again")?;
        assert!(said.contains("meine") && !said.contains("fremde"), "{said}");
        // Moved for good, a folder is not named either.
        std::fs::rename(&other, here.join("moved"))?;
        std::os::unix::fs::symlink("moved", &other)?;
        std::fs::write(&theirs, "moved")?;
        let said = ask(&own, &theirs, 0).err().ok_or("git ran")?;
        assert!(
            said.starts_with("Git's settings in another folder"),
            "{said}"
        );
        std::fs::remove_dir_all(&here)?;
        Ok(())
    }
}
