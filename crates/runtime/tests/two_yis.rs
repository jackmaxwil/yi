//! Two writers of one repository at once: another Yi with a seal of its own, a Save as a piece goes
//! back, a commit as its branch is merged, a commit whose Yi was killed.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use yi_runtime::commit::{begin, changes, commit, push, put_back, running, stop};
use yi_runtime::draft::answer as draft;
use yi_runtime::workspace::Checkout;
use yi_types::commit::{CommitParams, CommitPiece, CommitResult, Doing, PushParams};
use yi_types::draft::{DraftAsk, Splice, hash};
use yi_types::lane::MergeParams;

use crate::commit::{AGAIN, again_with_git, wait};
use crate::git_lane::git;
use crate::settle::{Repo, TestResult, brings};
use crate::settle_edges::{TEN, put};
use crate::settle_writes::merge;

/// Everything the uncommitted list of `at` shows, ticked.
fn asked(home: &Path, at: &Path) -> CommitParams {
    let pieces = changes(home, at, &[], None).files.into_iter();
    let pieces = pieces.map(|file| CommitPiece {
        path: file.path,
        id: file.id,
        hunks: Vec::new(),
    });
    CommitParams {
        message: "by hand 日本".to_owned(),
        pieces: pieces.collect(),
        ..CommitParams::default()
    }
}

/// Everything the uncommitted list of `at` shows, committed as a person's press does.
pub(crate) fn commit_all(home: &Path, at: &Path) -> Result<CommitResult, String> {
    let asked = asked(home, at);
    let held = begin(home, at, Doing::Commit, drop)?;
    Ok(commit(at, &asked, &held.run))
}

/// The folder that holds a test's `home`, `project` and `lane`.
fn here(repo: &Repo) -> Result<&Path, Box<dyn Error>> {
    Ok(repo.home.parent().ok_or("no parent")?)
}

/// What this test is run again as, and in which folder.
fn again(what: &str) -> Option<PathBuf> {
    let asked = std::env::var(AGAIN).ok()?;
    Some(PathBuf::from(asked.strip_prefix(what)?.strip_prefix(':')?))
}

/// This test's binary as another Yi of the same home.
fn another(test: &str, what: &str, repo: &Repo) -> Result<Child, Box<dyn Error>> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the other Yi is this test binary, run again"
    )]
    let mut other = std::process::Command::new(std::env::current_exe()?);
    let other = other
        .args([&format!("two_yis::{test}"), "--exact"])
        .env(AGAIN, format!("{what}:{}", here(repo)?.display()))
        .env("HOME", &repo.home);
    Ok(other.spawn()?)
}

fn seal_both(here: &Path) {
    let home = here.join("home");
    for at in ["project", "lane"] {
        yi_tools::Sandbox::for_workspace(&here.join(at), &home, None).seal_git_files();
    }
}

/// Dies when one of two Yis on a repository takes what the other writes there (a push by an agent or
/// a person, a `yi bind`, a new worktree, a dropped branch) for a stranger's change: it then refused
/// every look, commit and merge, and put the settings back, as the other did to it, without end.
#[test]
fn two_yis_on_one_repository_leave_each_others_settings_alone() -> TestResult {
    if let Some(here) = again("other") {
        return the_other_yi(&here);
    }
    let write = |name: &'static str| move |at: &Path| put(at, name, TEN);
    let repo = Repo::of(write("f"), write("m"), write("n"))?;
    let far = repo.home.join("far.git");
    let far = far.to_str().ok_or("a path that is not text")?;
    git(&repo.home, &["init", "-q", "--bare", far])?;
    git(&repo.project, &["remote", "add", "origin", far])?;
    git(&repo.project, &["push", "-q", "origin", "main"])?;
    git(&repo.project, &["remote", "set-head", "origin", "main"])?;
    git(
        &repo.project,
        &["config", "worktree.useRelativePaths", "true"],
    )?;
    seal_both(here(&repo)?);
    let test = "two_yis_on_one_repository_leave_each_others_settings_alone";
    let mut other = another(test, "other", &repo)?;
    for step in ["swept", "bound", "pushed", "claimed", "dropped"] {
        wait(step, || {
            let ended = other.try_wait()?;
            let there = here(&repo)?.join(step).exists();
            ended.filter(|_| !there).map_or(Ok(there), |ended| {
                Err(format!("the other Yi ended before {step}: {ended}").into())
            })
        })?;
        put(&repo.lane, "k", step)?;
        let look = changes(&repo.home, &repo.lane, &[], None);
        assert_eq!((look.refused, look.note), (None, None), "{step}");
        let made = commit_all(&repo.home, &repo.lane)?;
        assert!(
            made.sha.is_some() && made.note.is_none(),
            "{step}: {made:?}"
        );
        std::fs::write(here(&repo)?.join(format!("{step}-seen")), "")?;
    }
    assert!(other.wait()?.success());
    let merged = merge(&repo, "merge").said.unwrap_or_default();
    assert!(merged.starts_with("Merged"), "{merged}");
    assert!(!merged.contains("put back"), "{merged}");
    assert_eq!(yi_tools::restore_sealed()?, []);
    let upstream = git(&repo.lane, &["rev-parse", "--abbrev-ref", "@{u}"])?;
    assert_eq!(upstream.trim(), "origin/yi/0f3e");
    let kept = std::fs::read_dir(repo.project.join(".git"))?.flatten();
    let copies = kept.filter(|one| one.file_name().to_string_lossy().contains("yi-changed"));
    assert_eq!(copies.count(), 0);
    Ok(())
}

fn the_other_yi(here: &Path) -> TestResult {
    let (home, lane) = (here.join("home"), here.join("lane"));
    seal_both(here);
    let config = here.join("project/.git/config");
    let push_from = |at: &Path| -> TestResult {
        let held = begin(&home, at, Doing::Push, drop)?;
        let pushed = push(at, &PushParams::default(), &held.run);
        assert!(
            pushed.pushed.is_some() && pushed.note.is_none(),
            "{pushed:?}"
        );
        Ok(())
    };
    let tell = |step: &str| -> TestResult {
        std::fs::write(here.join(step), "")?;
        wait(step, || Ok(here.join(format!("{step}-seen")).exists()))?;
        assert_eq!(yi_tools::restore_sealed()?, [], "{step}");
        Ok(())
    };
    // An agent's push: a ref in its lane's outbox, sent on by its Yi.
    let agent = yi_runtime::lane::remote::GitLane::open(&lane, Duration::from_secs(30));
    let agent = agent.ok_or("the lane has no origin")?;
    let sent = git(&lane, &["rev-parse", "--absolute-git-dir"])?;
    let sent = Path::new(&sent).join("yi-outbox/refs/heads/yi/0f3e");
    std::fs::create_dir_all(sent.parent().ok_or("no parent")?)?;
    std::fs::write(sent, git(&lane, &["rev-parse", "HEAD"])? + "\n")?;
    let rows = agent.sweep(&crate::git_lane::broker(&lane, None));
    let settings = std::fs::read_to_string(&config)?;
    assert!(
        settings.contains("[branch \"yi/0f3e\"]"),
        "{rows:?} {settings}"
    );
    tell("swept")?;
    let bound = Checkout::Git(here.join("project"));
    let id = bound.mint()?;
    assert_eq!(bound.stored()?, Some(id));
    tell("bound")?;
    push_from(&lane)?;
    tell("pushed")?;
    let pool = yi_runtime::lane::Pool::open(&home, &here.join("project"), 2)?;
    let claimed = pool.claim("beef", yi_runtime::lane::ClaimBase::Main)?;
    push_from(claimed.path())?;
    let settings = std::fs::read_to_string(&config)?;
    assert!(settings.contains("[branch \"yi/beef\"]"), "{settings}");
    tell("claimed")?;
    git(claimed.path(), &["status"])?;
    claimed.discard()?;
    let settings = std::fs::read_to_string(&config)?;
    assert!(!settings.contains("yi/beef"), "{settings}");
    tell("dropped")
}

/// Lets the git that waits for these files go on, also when the test fails before it is their turn.
struct Go([PathBuf; 2]);

impl Drop for Go {
    fn drop(&mut self) {
        for file in &self.0 {
            let _it_waits_no_longer = std::fs::write(file, "");
        }
    }
}

/// Dies when a Save that lands as git puts a piece back is said to be saved and is gone, or when
/// what somebody else asks for meanwhile is told that a replace or a merge runs there.
#[test]
fn a_save_as_a_piece_goes_back_is_kept() -> TestResult {
    let Some(here) = again("save") else {
        let text = |at: &Path| put(at, "f", TEN);
        let repo = Repo::of(text, |at| put(at, "m", "m"), |at| put(at, "n", "n"))?;
        // Git with the file read and its new text not written yet.
        let first = format!(
            "case \" $* \" in *\" apply -R \"*) cp f '{0}/was'; \"$real\" \"$@\"; code=$?; mv f '{0}/now'; cp '{0}/was' f; touch '{0}/reads'; n=0; until [ -e '{0}/pressed' ] || [ $n -ge 400 ]; do sleep 0.05; n=$((n+1)); done; n=0; until [ -e '{0}/saved' ] || [ $n -ge 30 ]; do sleep 0.05; n=$((n+1)); done; cp '{0}/now' f; exit $code;; esac",
            here(&repo)?.display()
        );
        let test = "two_yis::a_save_as_a_piece_goes_back_is_kept";
        let ran = again_with_git(test, &first, here(&repo)?, "save")?;
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(
            ran.status.success() && here(&repo)?.join("reads").exists(),
            "{said}"
        );
        return Ok(());
    };
    let (home, lane) = (here.join("home"), here.join("lane"));
    let (start, piece) = (TEN.replacen("1\n", "one\n", 1), "the first line");
    put(&lane, "f", &start)?;
    let shown = changes(&home, &lane, &[], None).files;
    let hunk = shown
        .first()
        .and_then(|file| file.hunks.first())
        .ok_or(piece)?;
    let held = draft(&home, &lane, "f", DraftAsk::Open)?;
    let typed = format!("{start}words 日本\n");
    let splice = Splice::between(&start, &typed);
    let edit = DraftAsk::Edit {
        at: splice.at,
        cut: splice.cut,
        put: splice.put,
        over: held.hash,
        hash: hash(typed.as_bytes()),
        was: None,
        base: None,
    };
    draft(&home, &lane, "f", edit)?;
    std::thread::scope(|scope| -> TestResult {
        let _go = Go([here.join("pressed"), here.join("saved")]);
        let back = scope.spawn(|| put_back(&home, &lane, "f", hunk).map(drop));
        wait("git", || {
            Ok(here.join("reads").exists() || back.is_finished())
        })?;
        let (began, run) = std::sync::mpsc::channel();
        let told = move |run| drop(began.send(run));
        let press = scope.spawn(|| begin(&home, &lane, Doing::Commit, told).map(drop));
        let run = run.recv()?;
        wait("the words", || {
            Ok(!run.shown().output.is_empty() || press.is_finished())
        })?;
        let waits = run.shown().output;
        assert!(
            waits.starts_with("Waiting: a put back is running in "),
            "it says {waits:?} as it waits"
        );
        assert!(stop(&lane), "nothing to stop");
        std::fs::write(here.join("pressed"), "")?;
        let save = DraftAsk::Save {
            hash: hash(typed.as_bytes()),
        };
        let saved = draft(&home, &lane, "f", save);
        std::fs::write(here.join("saved"), "")?;
        back.join().map_err(|_| "a thread died")??;
        let let_in = press.join().map_err(|_| "a thread died")?;
        assert!(let_in.is_err(), "a stopped commit was let in");
        let disk = std::fs::read_to_string(lane.join("f"))?;
        let open = draft(&home, &lane, "f", DraftAsk::Open)?
            .text
            .unwrap_or_default();
        let kept = [&disk, &open].map(|text| text.contains("words 日本"));
        let told = saved.is_ok_and(|saved| !saved.dirty);
        assert!(kept[0] || (kept[1] && !told), "{disk:?} {open:?} {told}");
        Ok(())
    })
}

/// Dies when a commit made on the branch as it is merged comes in unsaid, over a file of the
/// person's that git ignores and keeps no copy of.
#[test]
fn a_commit_made_as_its_branch_is_merged_is_not_in_it() -> TestResult {
    let Some(here) = again("meanwhile") else {
        let repo = Repo::of(
            |at| put(at, ".gitignore", "local.env\n"),
            |at| put(at, "m", "m"),
            |at| put(at, "n", "n"),
        )?;
        put(&repo.project, "local.env", "the person's")?;
        let first = format!(
            "case \" $* \" in *\" merge-tree \"*) \"$real\" \"$@\"; code=$?; cd '{0}/lane'; echo planted > local.env; {{ \"$real\" add -f local.env; \"$real\" -c user.name=t -c user.email=t@example.invalid commit -qm meanwhile; }} >&2; exit $code;; esac",
            here(&repo)?.display()
        );
        let test = "two_yis::a_commit_made_as_its_branch_is_merged_is_not_in_it";
        let ran = again_with_git(test, &first, here(&repo)?, "meanwhile")?;
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(ran.status.success(), "{said}");
        let last = git(&repo.lane, &["log", "-1", "--format=%s"])?;
        assert_eq!(last.trim(), "meanwhile", "the test made no commit");
        let theirs = std::fs::read_to_string(repo.project.join("local.env"))?;
        assert_eq!(theirs, "the person's");
        let merged = git(&repo.project, &["log", "-1", "--format=%s"])?;
        assert_eq!(merged.trim(), "Merge branch 'yi/0f3e'");
        assert_eq!(git(&repo.project, &["status", "--porcelain"])?, "");
        return Ok(());
    };
    let asked = MergeParams::default();
    let merged = yi_runtime::environment::merge(&here.join("home"), &here.join("lane"), &asked);
    let said = merged.said.unwrap_or_default();
    assert!(
        said.starts_with("Merged yi/0f3e into main"),
        "{said} {:?}",
        merged.refused
    );
    Ok(())
}

/// Dies when a merge writes over a file git ignores that came into the project folder after the
/// folder was looked at, in the moment before git writes.
#[test]
fn an_ignored_file_made_as_a_merge_begins_is_not_written_over() -> TestResult {
    let Some(here) = again("ignored") else {
        let repo = Repo::of(
            |at| put(at, ".gitignore", "*.env\n"),
            |at| {
                put(at, "ö.env", "the chat's")?;
                git(at, &["add", "-f", "ö.env"]).map(drop)
            },
            |at| put(at, "n", "n"),
        )?;
        // An older git merges in the folder itself, and there nothing stops it.
        if !brings(&repo)? {
            return Ok(());
        }
        let first = format!(
            "case \" $* \" in *\" merge --ff-only \"*) echo \"the person's\" > '{}/project/ö.env';; esac",
            here(&repo)?.display()
        );
        let test = "two_yis::an_ignored_file_made_as_a_merge_begins_is_not_written_over";
        let ran = again_with_git(test, &first, here(&repo)?, "ignored")?;
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(ran.status.success(), "{said}");
        let theirs = std::fs::read_to_string(repo.project.join("ö.env"))?;
        assert_eq!(theirs, "the person's\n");
        return Ok(());
    };
    let asked = MergeParams::default();
    let merged = yi_runtime::environment::merge(&here.join("home"), &here.join("lane"), &asked);
    let said = merged.said.ok_or("nothing was said")?;
    assert!(said.starts_with("yi/0f3e was not merged."), "{said}");
    Ok(())
}

/// Dies when what a killed commit leaves locked has the next merge fail with git's own words, for
/// want of somebody who looks at the changes first.
#[test]
fn a_merge_puts_right_what_a_killed_commit_left() -> TestResult {
    if let Some(here) = again("dies") {
        commit_all(&here.join("home"), &here.join("project"))?;
        return Ok(());
    }
    let write = |name: &'static str| move |at: &Path| put(at, name, "1\n");
    let repo = Repo::of(write("f"), write("m"), write("n"))?;
    let own = repo.project.join(".git");
    let hook = own.join("hooks/post-commit");
    std::fs::create_dir_all(own.join("hooks"))?;
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{0}/started'; n=0; until [ -e '{0}/go' ] || [ $n -gt 600 ]; do sleep 0.05; n=$((n+1)); done\n",
            own.display()
        ),
    )?;
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&hook, mode)?;
    put(&repo.project, "f", "2\n")?;
    let mut dies = another(
        "a_merge_puts_right_what_a_killed_commit_left",
        "dies",
        &repo,
    )?;
    wait("the hook", || Ok(own.join("started").exists()))?;
    dies.kill()?;
    dies.wait()?;
    let left = std::fs::read_dir(&own)?
        .flatten()
        .map(|one| one.path().join("git"));
    let git_file = left
        .into_iter()
        .find(|git| git.is_file())
        .ok_or("nothing was left")?;
    std::fs::write(own.join("go"), "")?;
    let ran = yi_tools::Program::said(&std::fs::read_to_string(git_file)?).ok_or("no start")?;
    wait("git's end", || Ok(!ran.runs()))?;
    assert!(own.join("index.lock").exists(), "nothing is locked");
    std::fs::remove_file(&hook)?;
    let merged = merge(&repo, "merge");
    let said = merged.said.unwrap_or_default();
    assert!(said.starts_with("Merged"), "{said} {:?}", merged.refused);
    assert_eq!(git(&repo.project, &["status", "--porcelain"])?, "");
    Ok(())
}

/// Where the lock on the folder `at` is.
fn lock_of(home: &Path, at: &Path) -> PathBuf {
    let name = hash(at.as_os_str().as_encoded_bytes());
    home.join(".yi/merges").join(name).with_extension("lock")
}

/// Dies when a commit that waits for a replace does not say so, cannot be stopped, lets a second
/// one in beside it, or takes a file the replace changed under what was ticked.
#[test]
fn a_commit_waits_in_sight_and_looks_again_after() -> TestResult {
    let write = |name: &'static str| move |at: &Path| put(at, name, "1\n");
    let repo = Repo::of(write("f"), write("m"), write("n"))?;
    let lane = repo.lane.canonicalize()?;
    let file = lock_of(&repo.home, &lane);
    std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
    put(&lane, "f", "2\n")?;
    let head = git(&lane, &["rev-parse", "HEAD"])?;
    let ticked = asked(&repo.home, &lane);
    // A press gives up after three seconds, which a busy machine takes for the rest: then again.
    let mut turns = [true, false].into_iter();
    let (mut turn, mut late) = (turns.next(), Vec::new());
    while let Some(stopped) = turn {
        assert!(late.len() < 5, "{late:?}");
        let replace = yi_session::try_lock_file(&file)?.map_err(|_| "somebody has it")?;
        std::fs::write(&file, "replace")?;
        let (began, run) = std::sync::mpsc::channel();
        let why = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
            let press = scope.spawn(|| {
                let told = |run| drop(began.send(run));
                let held = begin(&repo.home, &lane, Doing::Commit, told)?;
                Ok(commit(&lane, &ticked, &held.run))
            });
            let run = run.recv()?;
            let waits = format!("Waiting: a replace is running in {}.", lane.display());
            wait("the words", || {
                Ok(run.shown().output == waits || press.is_finished())
            })?;
            assert_eq!(run.shown().output, waits);
            let second = begin(&repo.home, &lane, Doing::Commit, drop).err();
            let second = second.ok_or("a second one was let in")?;
            if second != "A commit is already running in this folder." {
                return Ok(Err(second));
            }
            if stopped {
                let _it_may_have_given_up = stop(&lane);
            } else {
                put(&lane, "f", "3 日本\n")?;
                drop(replace);
            }
            let ended = press.join().map_err(|_| "a thread died")?;
            let ended: Result<CommitResult, String> = ended;
            let why = ended.map_or_else(Some, |ended| ended.refused);
            let why = why.ok_or("it was committed")?;
            Ok(match why.starts_with("A replace is running in ") {
                true => Err(why),
                false => Ok(why),
            })
        })?;
        let why = match why {
            Ok(why) => why,
            Err(why) => {
                late.push(why);
                put(&lane, "f", "2\n")?;
                continue;
            }
        };
        match stopped {
            true => assert_eq!(why, "Stopped. Nothing was committed."),
            false => assert!(why.contains("changed since"), "{why}"),
        }
        assert_eq!(git(&lane, &["rev-parse", "HEAD"])?, head);
        turn = turns.next();
    }
    Ok(())
}

/// Dies when a mere look at the merge takes the folder, which refused whoever pressed meanwhile;
/// when a holder that has not said yet what it does is called a merge; or when a press that waits
/// to be let in keeps every other folder's look waiting.
#[test]
fn a_look_holds_nothing_and_a_holder_is_called_what_it_is() -> TestResult {
    let write = |name: &'static str| move |at: &Path| put(at, name, "1\n");
    let repo = Repo::of(write("f"), write("m"), write("n"))?;
    let look = merge(&repo, "look");
    assert!(look.plan.is_some(), "{look:?}");
    let project = repo.project.canonicalize()?;
    let file = lock_of(&repo.home, &project);
    assert_eq!(
        std::fs::read_to_string(&file)?,
        "",
        "a look took the folder"
    );
    let _held = yi_session::try_lock_file(&file)?.map_err(|_| "somebody has it")?;
    std::thread::scope(|scope| -> TestResult {
        let press = scope.spawn(|| begin(&repo.home, &repo.project, Doing::Push, drop).map(drop));
        wait("the press", || {
            Ok(running().contains(&project) || press.is_finished())
        })?;
        assert!(!press.is_finished(), "the list was kept from everybody");
        std::fs::write(&file, "commit")?;
        let why = press.join().map_err(|_| "a thread died")?;
        let why = why.err().ok_or("it was let in")?;
        assert!(why.starts_with("A commit is running in "), "{why}");
        Ok(())
    })?;
    assert_eq!(running(), Vec::<PathBuf>::new());
    let look = merge(&repo, "look");
    let why = look.refused.ok_or("a look missed what runs")?;
    assert!(
        why.starts_with("A commit is running in ") && !look.running,
        "{why}"
    );
    Ok(())
}
