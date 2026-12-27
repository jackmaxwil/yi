//! What an independent review of settling found by trying to break it: renames, links, broken
//! text, twins and a person's git settings.
use std::path::{Path, PathBuf};

use yi_runtime::draft::{answer, bring, bring_telling, drafts_dir};
use yi_types::draft::DraftAsk;
use yi_types::settle::{BringAsk, SettleAsk, Side, WHOLE, left, text_of};

use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::settle::{Desk, Repo, TestResult, brings, clashes, first, pick, type_into};
use crate::settle_writes::merge;

pub(crate) const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n日\n";
const START: SettleAsk = SettleAsk::Start { again: false };

pub(crate) fn put(at: &Path, name: &str, text: impl AsRef<[u8]>) -> TestResult {
    let file = at.join(name);
    std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
    Ok(std::fs::write(file, text)?)
}

pub(crate) fn five(text: &str) -> String {
    TEN.replace("5\n", &format!("{text}\n"))
}

/// `f` clashing on its fifth line.
fn clashing() -> Result<Repo, Box<dyn std::error::Error>> {
    Repo::of(
        |at| put(at, "f", TEN),
        |at| put(at, "f", five("mine")),
        |at| put(at, "f", five("main")),
    )
}

/// Dies with git's own marks taken for a side's text and committed: a file both sides renamed, or
/// one renamed onto a name the other side made, comes back from git with them already in it.
#[test]
fn a_clash_in_a_renamed_file_is_refused_before_it_is_begun() -> TestResult {
    let twice = Repo::of(
        |at| put(at, "a.txt", TEN),
        |at| {
            git(at, &["mv", "a.txt", "ours.txt"])?;
            put(at, "ours.txt", five("mine"))
        },
        |at| {
            git(at, &["mv", "a.txt", "main.txt"])?;
            put(at, "main.txt", five("mainline"))
        },
    )?;
    let onto = Repo::of(
        |at| put(at, "a.txt", TEN),
        |at| {
            git(at, &["mv", "a.txt", "b.txt"])?;
            put(at, "b.txt", five("mine"))
        },
        |at| {
            put(at, "a.txt", five("mainline"))?;
            put(at, "b.txt", "another file\n")
        },
    )?;
    let kind = Repo::of(
        |at| put(at, "z", "z\n"),
        |at| put(at, "日本", "a file\n"),
        |at| put(at, "日本/b", "in a folder\n"),
    )?;
    for (repo, why) in [
        (twice, "was renamed while both sides changed it"),
        (onto, "b.txt was renamed while both sides changed it"),
        (kind, "日本 is a file on one side and something else"),
    ] {
        if !brings(&repo)? {
            return Ok(());
        }
        let begun = repo.bring(BringAsk::Start)?;
        let said = begun.refused.unwrap_or_default();
        assert!(!begun.active && said.contains(why), "{said}");
        assert!(
            said.ends_with("Merge main in with git, or ask Yi to."),
            "{said}"
        );
        assert!(!repo.bring(BringAsk::Look)?.active);
        let left = std::fs::read_dir(drafts_dir(&repo.home));
        assert_eq!(left.map_or(0, Iterator::count), 0);
    }
    Ok(())
}

/// Dies with a file only one side renamed no longer settled by its lines.
#[test]
fn a_file_one_side_renamed_is_settled_by_line() -> TestResult {
    let repo = Repo::of(
        |at| put(at, "a.txt", TEN),
        |at| {
            git(at, &["mv", "a.txt", "é.txt"])?;
            put(at, "é.txt", five("mine"))
        },
        |at| put(at, "a.txt", five("mainline")),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    let begun = repo.bring(BringAsk::Start)?;
    assert_eq!(
        begun.files.first().map(|f| (&*f.path, f.left)),
        Some(("é.txt", 1))
    );
    repo.all("é.txt", &Side::Both)?;
    assert!(!repo.bring(BringAsk::Finish)?.active);
    let text = std::fs::read_to_string(repo.lane.join("é.txt"))?;
    assert_eq!(text, five("mine\nmainline"));
    Ok(())
}

fn twins() -> Result<Desk, Box<dyn std::error::Error>> {
    let was = "x\n1\n2\n3\n4\n5\nx\n";
    Desk::clash(was, &was.replace('x', "mine"), &was.replace('x', "theirs"))
}

/// Dies with an answer given to one of two clashes of the same texts found on the other, or a
/// press on one settling the other, once the file changed at the first.
#[test]
fn an_answer_never_lands_on_a_clash_of_the_same_texts() -> TestResult {
    let desk = twins()?;
    let id = first(&desk.start()?)?;
    let settled = desk.pick(&id, Side::Theirs)?;
    assert_eq!(left(&settled.pieces), 1);
    desk.put("newer\n1\n2\n3\n4\n5\ntheirs\n")?;
    let moved = desk.start()?;
    let last = moved.pieces.iter().rfind(|piece| piece.is_clash());
    assert!(
        last.is_some_and(|piece| piece.is_open()),
        "{:?}",
        moved.pieces
    );

    let desk = twins()?;
    let id = first(&desk.start()?)?;
    desk.put("newer\n1\n2\n3\n4\n5\ntheirs\n")?;
    let late = desk.pick(&id, Side::Theirs)?;
    assert!(late.stale && left(&late.pieces) == 2, "{:?}", late.pieces);
    Ok(())
}

/// Dies with a merge the person has under way in the project folder thrown away by ours.
#[test]
fn a_merge_of_the_persons_own_is_left_alone() -> TestResult {
    let repo = Repo::of(
        |at| put(at, "f", TEN),
        |at| put(at, "g", "mine\n"),
        |at| put(at, "h", "main\n"),
    )?;
    let at = &repo.project;
    git(at, &["switch", "-q", "-c", "side", "HEAD~1"])?;
    put(at, "s", "s\n")?;
    repo.commit(at, "side")?;
    git(at, &["switch", "-q", "main"])?;
    git(at, &["merge", "-q", "--no-commit", "-s", "ours", "side"])?;
    let begun = std::fs::read(at.join(".git/MERGE_HEAD"))?;
    let merged = merge(&repo, "merge");
    let why = merged.refused.ok_or("not refused")?;
    assert!(why.contains("a merge of its own under way"), "{why}");
    assert_eq!(std::fs::read(at.join(".git/MERGE_HEAD"))?, begun);
    Ok(())
}

/// Dies with bytes nobody changed rewritten in a file that is not all text: an emoji cut short is
/// as many bytes as what it was read as.
#[test]
fn a_file_with_broken_text_is_settled_whole() -> TestResult {
    let with = |end: &str| [b"one\ncaf\xF0\x9F\x98\nthree\n", end.as_bytes()].concat();
    let repo = Repo::of(
        |at| put(at, "f", with("")),
        |at| put(at, "f", with("mine\n")),
        |at| put(at, "f", with("main\n")),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    assert!(repo.settle("f", START)?.whole.is_some());
    repo.settle("f", pick(WHOLE, Side::Yours, None))?;
    assert!(!repo.bring(BringAsk::Finish)?.active);
    assert_eq!(std::fs::read(repo.lane.join("f"))?, with("mine\n"));
    Ok(())
}

/// Dies with a person's git settings read into a merge: every file called binary lost all of one
/// side without a word, and context joined two changes into one clash.
#[test]
fn a_persons_git_settings_do_not_change_what_clashes() -> TestResult {
    let was = "a\nb\nc\nd\ne\nf\n";
    let desk = Desk::clash(was, &was.replace('a', "MINE"), &was.replace('f', "日本"))?;
    // Git reads a repository's settings from the folder it runs in, as it does the person's own.
    git(&desk.home, &["init", "-q"])?;
    git(&desk.home, &["config", "diff.interHunkContext", "9"])?;
    put(&desk.home, "attributes", "* binary\n")?;
    let attributes = desk.home.join("attributes");
    let attributes = attributes.to_str().ok_or("a path that is not text")?;
    git(&desk.home, &["config", "core.attributesFile", attributes])?;
    let merged = desk.start()?;
    assert_eq!(text_of(&merged.pieces), "MINE\nb\nc\nd\ne\n日本\n");
    assert_eq!(left(&merged.pieces), 0);

    let far = was.replace('a', "A").replace('f', "F");
    let desk = Desk::clash(was, &far, &was.replace('c', "日本"))?;
    git(&desk.home, &["init", "-q"])?;
    git(&desk.home, &["config", "diff.interHunkContext", "9"])?;
    assert_eq!(
        left(&desk.start()?.pieces),
        0,
        "three changes, none on another"
    );
    Ok(())
}

/// Dies with the agent's half-written file merged with marks into it as the merge is finished:
/// `merge.autostash` puts it aside and back.
#[test]
fn finishing_never_stashes_what_the_agent_is_writing() -> TestResult {
    let both = |at: &Path, f: &str, g: &str| put(at, "f", f).and_then(|()| put(at, "g", g));
    let repo = Repo::of(
        |at| both(at, TEN, TEN),
        |at| both(at, &five("mine"), TEN),
        |at| both(at, &five("main"), &five("main")),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    git(&repo.project, &["config", "merge.autostash", "true"])?;
    repo.bring(BringAsk::Start)?;
    repo.all("f", &Side::Theirs)?;
    put(&repo.lane, "g", five("the agent is writing"))?;
    let refused = repo.bring(BringAsk::Finish)?;
    let said = refused.said.unwrap_or_default();
    assert!(
        refused.active && said.starts_with("Nothing was changed: "),
        "{said}"
    );
    let text = std::fs::read_to_string(repo.lane.join("g"))?;
    assert_eq!(text, five("the agent is writing"));
    assert_eq!(std::fs::read_to_string(repo.lane.join("f"))?, five("mine"));
    Ok(())
}

/// Dies with a link both sides changed that no press settles: it was looked up as what it points
/// at.
#[cfg(unix)]
#[test]
fn a_link_both_sides_changed_is_settled_whole() -> TestResult {
    let link = |at: &Path, to: &str| -> TestResult {
        _ = std::fs::remove_file(at.join("link"));
        Ok(std::os::unix::fs::symlink(to, at.join("link"))?)
    };
    let repo = Repo::of(
        |at| {
            ["1", "2", "3"].iter().try_for_each(|n| put(at, n, n))?;
            link(at, "1")
        },
        |at| link(at, "2"),
        |at| link(at, "3"),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    let whole = repo.settle("link", START)?.whole.ok_or("not whole")?;
    assert_eq!(
        (whole.yours.text.as_deref(), whole.theirs.text.as_deref()),
        (Some("2"), Some("3"))
    );
    repo.settle("link", pick(WHOLE, Side::Theirs, None))?;
    assert!(!repo.bring(BringAsk::Finish)?.active);
    assert_eq!(
        std::fs::read_link(repo.lane.join("link"))?,
        PathBuf::from("3")
    );
    Ok(())
}

/// Dies with every answer thrown away by a look while the agent's rebase has the copy on no
/// branch, or the merge finished onto no branch.
#[test]
fn answers_are_kept_while_the_copy_is_on_no_branch() -> TestResult {
    let repo = clashing()?;
    if !brings(&repo)? {
        return Ok(());
    }
    repo.bring(BringAsk::Start)?;
    repo.all("f", &Side::Theirs)?;
    git(&repo.lane, &["checkout", "-q", "--detach"])?;
    assert!(repo.bring(BringAsk::Look)?.active);
    let why = repo
        .bring(BringAsk::Finish)
        .err()
        .ok_or("finished on no branch")?;
    assert!(why.contains("Your answers are kept"), "{why}");
    git(&repo.lane, &["checkout", "-q", "yi/0f3e"])?;
    let back = repo.bring(BringAsk::Look)?;
    assert_eq!(back.files.first().map(|file| file.left), Some(0));
    assert!(!repo.bring(BringAsk::Finish)?.active);
    Ok(())
}

/// Dies with a file saved, or main brought in, over a clash the person only said they would write.
#[test]
fn a_clash_waits_for_the_words_it_was_promised() -> TestResult {
    let desk = Desk::clash("x\n1\n", "mine\n1\n", "theirs\n1\n")?;
    let id = first(&desk.start()?)?;
    assert_eq!(left(&desk.pick(&id, Side::Own)?.pieces), 1);
    desk.save()?;
    assert_eq!(desk.file()?, "theirs\n1\n");
    desk.type_text("mine 日\n1\n")?;
    assert_eq!(left(&desk.start()?.pieces), 0);
    desk.save()?;
    assert_eq!(desk.file()?, "mine 日\n1\n");

    let desk = Desk::clash("x\n1\n", "mine\n1\n", "theirs\n1\n")?;
    let id = first(&desk.start()?)?;
    desk.settle(pick(&id, Side::Own, Some("")))?;
    desk.save()?;
    assert_eq!(desk.file()?, "1\n", "neither, by a press that says so");
    Ok(())
}

/// Dies with a Windows file written with other line ends since what replaced it had none.
#[test]
fn line_ends_outlive_a_file_that_has_none() -> TestResult {
    let desk = Desk::clash("a\r\nb\r\n", "a\nmine\n", "x")?;
    for id in clashes(&desk.start()?) {
        desk.pick(&id, Side::Yours)?;
    }
    desk.save()?;
    assert_eq!(desk.file()?, "a\r\nmine\r\n");
    Ok(())
}

/// Dies with a key typed in another file held up until git has made the merge.
#[test]
fn typing_elsewhere_does_not_wait_for_git() -> TestResult {
    let repo = Repo::of(
        |at| put(at, ".gitattributes", "f merge=wait\n").and_then(|()| put(at, "f", TEN)),
        |at| put(at, "f", five("mine")),
        |at| put(at, "f", five("main")),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    let dir = Scratch::new("yi-wait")?;
    let [began, go, ended] = ["began", "go", "ended"].map(|name| dir.join(name));
    let wait = format!(
        "touch '{}'; n=0; while [ ! -e '{}' ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n+1)); done; touch '{}'; exit 1",
        began.display(),
        go.display(),
        ended.display()
    );
    git(&repo.project, &["config", "merge.wait.driver", &wait])?;
    let other = dir.join("other");
    put(&other, "é.txt", "a\n")?;
    std::thread::scope(|scope| -> TestResult {
        let bring = scope.spawn(|| bring(&repo.home, &repo.lane, BringAsk::Start));
        while !began.exists() && !bring.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let typed = type_into(&repo.home, &other, "é.txt", "ab\n");
        let waited = ended.exists();
        std::fs::write(&go, "")?;
        let begun = bring.join().map_err(|_| "a thread died")??;
        typed?;
        assert!(!waited, "the key came in after git was done");
        assert_eq!(begun.files.len(), 1, "{begun:?}");
        Ok(())
    })
}

fn copy(from: &Path, to: &Path) -> TestResult {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// Dies with an empty second merge commit after the app went down as the first was done, or words
/// typed since lost with the merge that is put away.
#[test]
fn a_merge_that_is_in_already_is_only_put_away() -> TestResult {
    for typed in [false, true] {
        let repo = clashing()?;
        if !brings(&repo)? {
            return Ok(());
        }
        repo.bring(BringAsk::Start)?;
        repo.all("f", &Side::Theirs)?;
        let (drafts, kept) = (drafts_dir(&repo.home), repo.home.join("kept"));
        copy(&drafts, &kept)?;
        repo.bring(BringAsk::Finish)?;
        std::fs::remove_dir_all(&drafts)?;
        copy(&kept, &drafts)?;
        let head = git(&repo.lane, &["rev-parse", "HEAD"])?;
        if typed {
            // The merge notes its commit before the folder moves to it.
            let merge = std::fs::read_dir(&drafts)?.filter_map(|entry| {
                let file = entry.ok()?.path().join("merge.json");
                file.is_file().then_some(file)
            });
            let merge = merge.last().ok_or("no merge kept")?;
            let mut told: serde_json::Value = serde_json::from_slice(&std::fs::read(&merge)?)?;
            told["made"] = head.trim().into();
            std::fs::write(merge, told.to_string())?;
            type_into(&repo.home, &repo.lane, "f", &five("main 日"))?;
        }
        let (done, landed) = bring_telling(&repo.home, &repo.lane, BringAsk::Finish)?;
        assert_eq!(done.said.as_deref(), Some("main is in this chat now."));
        // The host that made it went before it could say so.
        let made = landed.map(|landed| (landed.was, landed.now));
        let tree = |commit| git(&repo.lane, &["rev-parse", commit]);
        let trees = (tree("HEAD^1^{tree}")?, tree("HEAD^{tree}")?);
        let trees = (trees.0.trim().to_owned(), trees.1.trim().to_owned());
        assert_eq!(made, typed.then_some(trees));
        assert!(!done.active && !repo.bring(BringAsk::Look)?.active);
        assert_eq!(git(&repo.lane, &["rev-parse", "HEAD"])?, head);
        let draft = answer(&repo.home, &repo.lane, "f", DraftAsk::Open)?;
        let text = if typed {
            five("main 日")
        } else {
            five("main")
        };
        assert_eq!(
            (draft.dirty, draft.merging, draft.text),
            (typed, None, Some(text))
        );
    }
    Ok(())
}
