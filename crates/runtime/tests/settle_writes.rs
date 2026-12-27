//! The gits that write a folder a person works in: two at once, one that does not end, one that
//! stops part way, and a file of the person's own where a new one goes.
use std::path::Path;
use std::time::Duration;

use yi_runtime::draft::{answer, drafts_dir};
use yi_types::draft::DraftAsk;
use yi_types::lane::{MergeParams, MergeResult};
use yi_types::settle::{BringAsk, BringResult, SettleAsk, Side, WHOLE};

use crate::git_lane::git;
use crate::settle::{Repo, TestResult, brings, pick};
use crate::settle_edges::{TEN, five, put};

pub(crate) const HANG: &str = "sleep 600; cat";

/// `_yi/merge` as the app sends it: `merge`, `look` or `stop`.
pub(crate) fn merge(repo: &Repo, ask: &str) -> MergeResult {
    let asked = MergeParams {
        dry: ask != "merge",
        stop: ask == "stop",
    };
    yi_runtime::environment::merge(&repo.home, &repo.lane, &asked)
}

pub(crate) fn until(mut met: impl FnMut() -> bool) -> TestResult {
    for _ in 0..6000 {
        if met() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("it never came to that".into())
}

/// Runs files named `*.big` through `smudge` as git writes them.
fn smudge(repo: &Repo, smudge: &str) -> TestResult {
    let set = |key: &str, to: &str| git(&repo.project, &["config", key, to]);
    set("filter.slow.required", "true")?;
    set("filter.slow.clean", "cat")?;
    set("filter.slow.smudge", smudge)?;
    Ok(())
}

/// The session removed `gone.txt`, changed `a é.txt` and made twelve files that git filters.
fn filtered(with: &str) -> Result<Repo, Box<dyn std::error::Error>> {
    let repo = Repo::of(
        |at| {
            put(at, ".gitattributes", "*.big filter=slow\n")?;
            put(at, ".gitignore", "*.env\n")?;
            put(at, "a é.txt", TEN)?;
            put(at, "gone.txt", TEN)
        },
        |at| {
            put(at, "a é.txt", five("mine"))?;
            std::fs::remove_file(at.join("gone.txt"))?;
            (10..22).try_for_each(|n| put(at, &format!("it's {n}.big"), "x\n"))
        },
        |at| put(at, "h", "main\n"),
    )?;
    smudge(&repo, with)?;
    Ok(repo)
}

/// The commands between backticks in `said`, each run as a person would in a shell.
fn follow(said: &str) -> TestResult {
    let advice: Vec<&str> = said.split('`').skip(1).step_by(2).collect();
    assert!(!advice.is_empty(), "no way back: {said}");
    for line in advice {
        let mut shell = yi_tools::keyless_command("sh");
        let ran = shell.args(["-c", line]).output()?;
        let why = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{line}: {why}");
    }
    Ok(())
}

/// Dies with a merge ended by a clock as it writes the project folder: it had five seconds.
#[test]
fn a_slow_merge_is_waited_for() -> TestResult {
    let repo = filtered("case %f in *14.big*) sleep 6;; esac; cat")?;
    let said = merge(&repo, "merge").said.unwrap_or_default();
    assert!(said.starts_with("Merged yi/0f3e"), "{said}");
    assert_eq!(git(&repo.project, &["status", "--porcelain"])?.trim(), "");
    Ok(())
}

/// Dies with a second merge run beside one that is writing the folder: git then holds every file
/// the first brought in for deleted, and the second told the person to delete the first's lock.
#[test]
fn a_second_merge_waits_for_no_one_and_touches_nothing() -> TestResult {
    let repo = filtered(HANG)?;
    let go = repo.home.join("go");
    let [began, go_] = [repo.home.join("began"), go.clone()].map(|at| at.display().to_string());
    let wait = format!("touch '{began}'; while [ ! -e '{go_}' ]; do sleep 0.05; done; cat");
    smudge(&repo, &wait)?;
    let two = repo.lane.with_file_name("two");
    let two_ = two.to_str().ok_or("a path that is not text")?;
    let add = ["worktree", "add", "-q", "-b", "yi/2222", two_, "HEAD~1"];
    git(&repo.project, &add)?;
    put(&two, "two", "two\n")?;
    repo.commit(&two, "another chat's work")?;
    std::thread::scope(|scope| -> TestResult {
        let first = scope.spawn(|| merge(&repo, "merge"));
        let ran = until(|| repo.home.join("began").exists());
        let other = MergeParams::default();
        let other = yi_runtime::environment::merge(&repo.home, &two, &other);
        let told = [merge(&repo, "merge"), merge(&repo, "look"), other];
        std::fs::write(&go, "")?;
        ran?;
        for told in told {
            let why = told.refused.clone().unwrap_or_default();
            assert!(why.starts_with("A merge is already running"), "{told:?}");
            assert!(told.running && told.said.is_none(), "{told:?}");
        }
        let said = first.join().map_err(|_| "a thread died")?.said;
        assert!(said.is_some_and(|said| said.starts_with("Merged yi/0f3e")));
        Ok(())
    })?;
    assert_eq!(git(&repo.project, &["status", "--porcelain"])?.trim(), "");
    assert!(repo.project.join("it's 21.big").exists());
    Ok(())
}

/// Dies with a filter that never ends holding the project folder for good, with files left there
/// that are not named, or with a way back that takes the person's own files or leaves git's.
#[test]
fn a_merge_that_hangs_is_stopped_and_put_back_as_it_says() -> TestResult {
    let repo = filtered(&format!("case %f in *21.big*) {HANG};; *) cat;; esac"))?;
    let at = &repo.project;
    put(at, "notes.txt", "mine, 日本\n")?;
    put(at, "k.env", "KEY\n")?;
    let status = ["status", "--porcelain", "--ignored"];
    let before = git(at, &status)?;
    let (first, stopped) = std::thread::scope(|scope| {
        let first = scope.spawn(|| merge(&repo, "merge"));
        let ran = until(|| at.join("it's 20.big").exists());
        let stopped = merge(&repo, "stop");
        let first = first.join().map_err(|_| "a thread died")?;
        ran.map(|()| (first, stopped))
    })?;
    let first = first.said.unwrap_or_default();
    assert!(
        first.starts_with("yi/0f3e was not merged. git stopped part way"),
        "{first}"
    );
    let said = stopped.said.unwrap_or_default();
    assert!(
        said.starts_with("Stopped. git stopped part way. It left "),
        "{said}"
    );
    assert!(
        said.contains("a é.txt") && said.contains("it's 10.big"),
        "{said}"
    );
    // Eleven new files and one changed; `gone.txt` too where git takes files away first.
    let cut = said.contains("[…] 10 of 13 files") || said.contains("[…] 10 of 12 files");
    assert!(cut && !said.contains("notes.txt"), "{said}");
    smudge(&repo, "cat")?;
    follow(&said)?;
    assert_eq!(git(at, &status)?, before);
    assert_eq!(
        std::fs::read_to_string(at.join("notes.txt"))?,
        "mine, 日本\n"
    );
    assert_eq!(std::fs::read_to_string(at.join("k.env"))?, "KEY\n");
    let again = merge(&repo, "stop").said;
    assert_eq!(
        again.as_deref(),
        Some("No merge is running in the project folder.")
    );
    let said = merge(&repo, "merge").said.unwrap_or_default();
    assert!(said.starts_with("Merged yi/0f3e"), "{said}");
    Ok(())
}

/// Dies with a merge whose git ended once its commit was made still said to be under way in the
/// project folder, so that every later one is refused.
#[test]
fn a_merge_that_ended_after_its_commit_is_over() -> TestResult {
    let repo = Repo::of(
        |at| put(at, "f", TEN).and_then(|()| put(at, "gone", "日本\n")),
        |at| Ok(std::fs::remove_file(at.join("gone"))?),
        |at| put(at, "f", five("main")),
    )?;
    // Git reads what a removed file held only to count its lines, which is after the commit.
    let gone = git(&repo.project, &["rev-parse", "HEAD:gone"])?;
    let (dir, name) = gone.trim().split_at(2);
    std::fs::remove_file(repo.project.join(".git/objects").join(dir).join(name))?;
    let said = merge(&repo, "merge").said.unwrap_or_default();
    assert!(said.starts_with("Merged yi/0f3e"), "{said}");
    put(&repo.lane, "more", "more\n")?;
    repo.commit(&repo.lane, "more work")?;
    let next = merge(&repo, "merge");
    assert_eq!(next.refused, None);
    assert!(
        next.said
            .is_some_and(|said| said.starts_with("Merged yi/0f3e"))
    );
    Ok(())
}

/// Dies with the project folder held for as long as a program lives that a merge driver of the
/// person's own left running.
#[test]
fn a_program_a_merge_leaves_running_does_not_hold_the_folder() -> TestResult {
    let repo = Repo::of(
        |at| put(at, ".gitattributes", "f merge=own\n").and_then(|()| put(at, "f", TEN)),
        |at| put(at, "f", TEN.replacen('2', "mine", 1)),
        |at| put(at, "f", TEN.replacen('9', "main", 1)),
    )?;
    // In a session of its own, so the end of git's group does not end it.
    let left = "import subprocess as s; s.Popen(['sleep', '20'], stdout=s.DEVNULL, stderr=s.DEVNULL, start_new_session=True)";
    let driver = format!("python3 -c \"{left}\"; git merge-file %A %O %B");
    git(&repo.project, &["config", "merge.own.driver", &driver])?;
    let said = merge(&repo, "merge").said.unwrap_or_default();
    assert!(said.starts_with("Merged yi/0f3e"), "{said}");
    let look = merge(&repo, "look");
    assert!(!look.running, "{:?}", look.refused);
    Ok(())
}

/// Dies with a person sent to put back what git never wrote, since somebody else wrote there.
#[test]
fn a_merge_that_wrote_nothing_says_so() -> TestResult {
    let repo = filtered("echo theirs > other.txt; echo no such tool 日 >&2; exit 1")?;
    let at = &repo.project;
    // Only new files that fail come in, so git writes none.
    git(
        &repo.lane,
        &["checkout", "-q", "main", "--", "gone.txt", "a é.txt"],
    )?;
    repo.commit(&repo.lane, "only new files")?;
    let said = merge(&repo, "merge").said.unwrap_or_default();
    assert!(
        at.join("other.txt").exists(),
        "the case is not the one meant"
    );
    assert!(
        said.starts_with("yi/0f3e was not merged. Nothing was changed: "),
        "{said}"
    );
    assert!(
        said.contains("no such tool 日") && !said.contains("stash"),
        "{said}"
    );
    Ok(())
}

/// Main took a file git filters, and `f` clashes; `z.bin` is settled whole.
pub(crate) fn bringing(with: &str) -> Result<Option<Repo>, Box<dyn std::error::Error>> {
    let repo = Repo::of(
        |at| {
            put(at, ".gitattributes", "*.big filter=slow\n")?;
            put(at, "z.bin", [0, 1])?;
            put(at, "f", TEN)
        },
        |at| put(at, "z.bin", [0, 2]).and_then(|()| put(at, "f", five("mine"))),
        |at| {
            put(at, "1.big", "x\n")?;
            put(at, "z.bin", [0, 3])?;
            put(at, "f", five("main"))
        },
    )?;
    if !brings(&repo)? {
        return Ok(None);
    }
    smudge(&repo, with)?;
    repo.bring(BringAsk::Start)?;
    repo.all("f", &Side::Yours)?;
    repo.settle("z.bin", pick(WHOLE, Side::Yours, None))?;
    Ok(Some(repo))
}

/// Whether a git writes a folder just now.
pub(crate) fn writes(repo: &Repo) -> bool {
    let merges = std::fs::read_dir(repo.home.join(".yi/merges"));
    let kept = merges.into_iter().flatten().flatten();
    let mut kept = kept.filter_map(|file| std::fs::read(file.path()).ok());
    // Git's number comes first there, and a word where only the folder is held.
    kept.any(|kept| kept.first().is_some_and(u8::is_ascii_digit))
}

/// Dies with a finish that hangs waited for by the press that ends it, answers lost with it, or
/// one that is changed meanwhile said to be taken when it is not in what is committed.
#[test]
fn a_finish_that_hangs_is_stopped_and_every_answer_kept() -> TestResult {
    for press in [BringAsk::Stop, BringAsk::Abandon] {
        let Some(repo) = bringing(HANG)? else {
            return Ok(());
        };
        let stopped =
            std::thread::scope(|scope| -> Result<BringResult, Box<dyn std::error::Error>> {
                let finish = scope.spawn(|| repo.bring(BringAsk::Finish));
                let ran = until(|| writes(&repo));
                let late = repo.settle("z.bin", pick(WHOLE, Side::Theirs, None));
                let read = repo.settle("z.bin", SettleAsk::Start { again: false });
                let stopped = repo.bring(press);
                let finish = finish.join().map_err(|_| "a thread died")??;
                ran?;
                let why = late
                    .err()
                    .ok_or("an answer was taken as git wrote the folder")?;
                assert!(why.contains("this was not taken"), "{why}");
                assert!(
                    read?
                        .whole
                        .is_some_and(|whole| whole.answer == Some(Side::Yours))
                );
                assert!(finish.active, "{finish:?}");
                Ok(stopped?)
            })?;
        let said = stopped.said.unwrap_or_default();
        assert_eq!(said, "Stopped. Nothing was changed. Your answers are kept.");
        assert!(stopped.active && stopped.files.iter().all(|file| file.left == 0));
        smudge(&repo, "cat")?;
        assert!(!repo.bring(BringAsk::Finish)?.active);
        assert_eq!(std::fs::read_to_string(repo.lane.join("f"))?, five("mine"));
        assert_eq!(std::fs::read(repo.lane.join("z.bin"))?, [0, 2]);
        assert_eq!(std::fs::read_dir(drafts_dir(&repo.home))?.count(), 0);
    }
    Ok(())
}

/// Dies with a file of the person's that git was told to ignore written over for good, since the
/// other side has one of that name now.
#[test]
fn a_file_git_ignores_is_never_written_over() -> TestResult {
    let track = |at: &Path, name: &str| -> TestResult {
        put(at, name, "sample\n")?;
        git(at, &["add", "-f", name])?;
        Ok(())
    };
    let ignored = "local.env\nout\nout/\n";
    // The new file, and what of the person's stands there: it, a folder on the way, a folder.
    for (new, own) in [
        ("local.env", "local.env"),
        ("out/a", "out"),
        ("out", "out/日"),
    ] {
        let repo = Repo::of(
            |at| put(at, ".gitignore", ignored).and_then(|()| put(at, "Read", TEN)),
            |at| put(at, "mine", "mine\n"),
            |at| track(at, new),
        )?;
        if !brings(&repo)? {
            break;
        }
        put(&repo.lane, own, "MY KEY\n")?;
        repo.bring(BringAsk::Start)?;
        let kept = repo.bring(BringAsk::Finish)?;
        let said = kept.said.unwrap_or_default();
        assert!(
            said.starts_with(&format!("Nothing was changed: {own} is in ")),
            "{said}"
        );
        assert_eq!(std::fs::read_to_string(repo.lane.join(own))?, "MY KEY\n");

        let repo = Repo::of(
            |at| put(at, ".gitignore", ignored).and_then(|()| put(at, "Read", TEN)),
            |at| track(at, new),
            |at| put(at, "main", "main\n"),
        )?;
        put(&repo.project, own, "MY KEY\n")?;
        let merged = merge(&repo, "merge");
        let why = merged.refused.ok_or(merged.said.unwrap_or_default())?;
        assert!(
            why.starts_with(&format!("Nothing was merged: {own} is in ")),
            "{why}"
        );
        assert_eq!(std::fs::read_to_string(repo.project.join(own))?, "MY KEY\n");
    }
    // The same file by other capitals is not the person's own.
    let repo = Repo::of(
        |at| put(at, "Read", TEN),
        |at| git(at, &["mv", "-f", "Read", "READ"]).map(|_| ()),
        |at| put(at, "main", "main\n"),
    )?;
    let merged = merge(&repo, "merge");
    assert!(
        merged.said.is_some_and(|said| said.starts_with("Merged ")),
        "{:?}",
        merged.refused
    );
    Ok(())
}

/// Dies with a finished merge that leaves a file of Windows line ends with words said to be
/// unsaved that nobody typed.
#[test]
fn a_finished_merge_leaves_no_unsaved_words() -> TestResult {
    // Mixed line ends on every side, and on main's alone.
    let every = [
        "a\r\nx\nb é\r\n",
        "a\r\nmine\nb é\r\n",
        "a\r\nmain\nb é\r\n",
    ];
    let one = [
        "a\r\nx\r\nb é\r\n",
        "a\r\nmine\r\nb é\r\n",
        "a\r\nmain\nb é\r\n",
    ];
    for [was, mine, main] in [every, one] {
        for side in [Side::Yours, Side::Both] {
            let repo = Repo::of(
                |at| put(at, "f", was),
                |at| put(at, "f", mine),
                |at| put(at, "f", main),
            )?;
            if !brings(&repo)? {
                return Ok(());
            }
            repo.bring(BringAsk::Start)?;
            repo.all("f", &side)?;
            assert!(!repo.bring(BringAsk::Finish)?.active);
            let draft = answer(&repo.home, &repo.lane, "f", DraftAsk::Open)?;
            assert!(!draft.dirty, "{side:?}: {:?}", draft.text);
        }
    }
    Ok(())
}
