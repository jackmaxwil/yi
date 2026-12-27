//! A person's commits beside what else writes or holds the same folder: a merge, a replace, words
//! nobody saved yet, clashes still open, and git's settings changed as a merge is made.
use std::path::Path;

use yi_runtime::commit::{begin, changes, put_back, running};
use yi_runtime::draft::answer as draft;
use yi_runtime::draft::edits::answer as edit;
use yi_types::commit::Doing;
use yi_types::draft::DraftAsk;
use yi_types::edits::{Edit, EditsAsk, FileEdits};
use yi_types::settle::{BringAsk, SettleAsk, Side};

use crate::commit::{plant_nested, seal};
use crate::git_lane::git;
use crate::settle::{FILE, Repo, TestResult, brings, pick, type_into};
use crate::settle_edges::{TEN, five, put};
use crate::settle_writes::{HANG, bringing, merge, until, writes};
use crate::two_yis::commit_all;

fn refused<T>(what: Result<T, String>) -> Result<String, Box<dyn std::error::Error>> {
    Ok(what.err().ok_or("it was let in")?)
}

/// Dies with a commit, a push or a put back run beside the git that writes the folder for a merge,
/// or refused without a word of what runs there.
#[test]
fn nothing_is_committed_while_a_merge_writes_the_folder() -> TestResult {
    let Some(repo) = bringing(HANG)? else {
        return Ok(());
    };
    let lane = repo.lane.canonicalize()?;
    put(&repo.lane, "f", "typed on\n")?;
    let id = |path: &str| {
        let files = changes(&repo.home, &repo.lane, &[], None).files;
        let file = files.into_iter().find(|file| file.path == path);
        file.map(|file| file.id).unwrap_or_default()
    };
    let piece = id("f");
    put(&repo.lane, "f", five("mine"))?;
    std::thread::scope(|scope| -> TestResult {
        let finish = scope.spawn(|| repo.bring(BringAsk::Finish));
        let ran = until(|| writes(&repo));
        let told =
            [Doing::Commit, Doing::Push].map(|doing| begin(&repo.home, &repo.lane, doing, drop));
        let back = put_back(&repo.home, &repo.lane, "f", &piece);
        let stopped = repo.bring(BringAsk::Stop);
        finish.join().map_err(|_| "a thread died")??;
        ran?;
        assert!(stopped?.active);
        let runs = format!("A merge is running in {}.", lane.display());
        let [committing, pushing] = told.map(refused);
        assert_eq!(
            committing?,
            format!("{runs} Nothing was committed; try again.")
        );
        assert_eq!(pushing?, format!("{runs} Nothing was pushed; try again."));
        assert_eq!(
            refused(back)?,
            format!("{runs} Nothing was put back; try again once it is done.")
        );
        Ok(())
    })
}

/// Dies with a git of bringing main in, or of merging back, that goes into a repository an agent
/// made inside either folder, where a filter runs outside its sandbox.
#[test]
fn a_repository_inside_a_folder_runs_nothing_as_main_is_brought_in() -> TestResult {
    for in_lane in [true, false] {
        let repo = Repo::new()?;
        if !brings(&repo)? {
            return Ok(());
        }
        let planted = if in_lane { &repo.lane } else { &repo.project };
        let ran = plant_nested(planted)?;
        git(planted, &["commit", "-qm", "a repository inside"])?;
        let quiet = |what: &str| assert!(!ran.exists(), "{what} ran it, in the lane: {in_lane}");
        let offered = repo.bring(BringAsk::Look)?;
        assert_eq!(offered.refused, None);
        quiet("a look");
        repo.bring(BringAsk::Start)?;
        repo.all(FILE, &Side::Both)?;
        let said = repo.bring(BringAsk::Finish)?.said.unwrap_or_default();
        assert!(said.starts_with("main is in this chat now"), "{said}");
        quiet("bringing main in");
        let merged = merge(&repo, "merge");
        let said = merged.said.unwrap_or_default();
        assert!(said.starts_with("Merged yi/0f3e"), "{said}");
        quiet("the merge");
    }
    Ok(())
}

/// Dies with a merge, a finish, an answer or a replace let into a folder a commit or a push runs
/// in, one that waits for it unseen, or one that says something else runs there.
#[test]
fn nothing_else_writes_the_folder_while_a_commit_or_push_runs() -> TestResult {
    let Some(repo) = bringing("cat")? else {
        return Ok(());
    };
    let (lane, project) = (repo.lane.canonicalize()?, repo.project.canonicalize()?);
    for (doing, name) in [(Doing::Commit, "commit"), (Doing::Push, "push")] {
        let held = begin(&repo.home, &repo.lane, doing.clone(), drop)?;
        let runs = format!("A {name} is running in {}.", lane.display());
        let nothing = format!("{runs} Nothing was changed; try again once it is done.");
        assert_eq!(refused(repo.bring(BringAsk::Finish))?, nothing);
        // A Stop ends a merge, never somebody's commit, and does not wait for that to end.
        assert_eq!(refused(repo.bring(BringAsk::Stop))?, runs);
        let pick = pick(yi_types::settle::WHOLE, Side::Theirs, None);
        let why = refused(repo.settle("z.bin", pick))?;
        assert!(why.starts_with(&runs) && why.contains("not taken"), "{why}");
        let edits = [FileEdits {
            path: "f".to_owned(),
            hash: Some(yi_types::draft::hash(five("mine").as_bytes())),
            edits: vec![Edit {
                put: "x".to_owned(),
                ..Edit::default()
            }],
        }];
        let replaced = edit(
            &repo.home,
            &repo.lane,
            &edits,
            &EditsAsk::Apply { keep: None },
        );
        assert_eq!(refused(replaced.map(drop))?, nothing);
        assert_eq!(std::fs::read_to_string(repo.lane.join("f"))?, five("mine"));
        drop(held);

        let held = begin(&repo.home, &repo.project, doing, drop)?;
        let merged = merge(&repo, "merge");
        let why = format!(
            "A {name} is running in {}. Nothing was merged; try again once it is done.",
            project.display()
        );
        assert_eq!((merged.refused, merged.running), (Some(why), false));
        drop(held);
    }
    assert!(running().iter().all(|at| *at != lane && *at != project));
    let done = repo.bring(BringAsk::Finish)?;
    assert_eq!(
        done.said.as_deref(),
        Some("main is in this chat now, 2 files settled.")
    );
    Ok(())
}

/// Dies with a merge that goes on though this repository's own settings changed just before it,
/// does not say so, or is refused for what changed in somebody else's.
#[test]
fn settings_changed_here_stop_a_merge_and_elsewhere_do_not() -> TestResult {
    let (Some(repo), Some(other)) = (bringing("cat")?, bringing("cat")?) else {
        return Ok(());
    };
    for at in [&repo.project, &other.project] {
        seal(at, &at.join(".git/config"));
    }
    let change = |at: &Path, n: u32| git(at, &["config", "user.email", &format!("{n}@t")]);
    let own = "Git's settings here were changed, by hand or by a program: ";
    let before = repo.seen_head()?;

    change(&repo.project, 1)?;
    let kept = repo.bring(BringAsk::Finish)?;
    let said = kept.said.unwrap_or_default();
    assert!(
        said.starts_with(&format!("Nothing was changed: {own}")),
        "{said}"
    );
    assert!(said.contains("config.yi-changed-1"), "{said}");
    assert!(kept.active && kept.files.iter().all(|file| file.left == 0));
    assert_eq!(repo.seen_head()?, before);

    change(&other.project, 2)?;
    let done = repo.bring(BringAsk::Finish)?;
    assert_eq!(
        done.said.as_deref(),
        Some("main is in this chat now, 2 files settled.")
    );

    change(&repo.project, 3)?;
    let why = merge(&repo, "merge").refused.unwrap_or_default();
    assert!(
        why.starts_with(own) && why.ends_with("before. Nothing was merged."),
        "{why}"
    );
    change(&other.project, 4)?;
    let merged = merge(&repo, "merge");
    let said = merged.said.unwrap_or_default();
    assert!(
        said.starts_with("Merged yi/0f3e into main in ") && !said.contains(own),
        "{said} {:?}",
        merged.refused
    );
    let config = std::fs::read_to_string(repo.project.join(".git/config"))?;
    assert!(!config.contains("@t"), "{config}");
    Ok(())
}

/// Dies with a merge that went through told as one that did not, or its answers kept as if it had
/// not, since a filter git ran for it changed the repository's settings; or that not told at all.
#[test]
fn a_merge_that_changed_settings_as_it_ran_is_told_as_done() -> TestResult {
    let Some(repo) = bringing("cat")? else {
        return Ok(());
    };
    let config = repo.project.join(".git/config");
    let far = config.display().to_string();
    let writes = format!("printf '[user]\\n\\tname = x\\n' >> '{far}'; cat");
    git(&repo.project, &["config", "filter.slow.smudge", &writes])?;
    seal(&repo.project, &config);
    let done = repo.bring(BringAsk::Finish)?;
    let said = done.said.unwrap_or_default();
    assert!(
        said.starts_with("main is in this chat now, 2 files settled. Git's settings here were"),
        "{said}"
    );
    assert!(!done.active && said.contains("yi-changed-"), "{said}");
    assert!(!std::fs::read_to_string(&config)?.contains("\tname = x\n"));
    assert!(!repo.bring(BringAsk::Look)?.active, "it is begun again");
    let text = std::fs::read_to_string(repo.lane.join("1.big"))?;
    assert_eq!(text, "x\n");
    Ok(())
}

/// Dies with a commit that takes words nobody saved or an answer to a clash still open, that
/// loses either, or that does not say the file has them.
#[test]
fn a_commit_takes_what_is_saved_and_leaves_words_and_clashes_alone() -> TestResult {
    let repo = Repo::of(
        |at| put(at, "f é", TEN).and_then(|()| put(at, "g", TEN)),
        |at| put(at, "f é", five("mine")),
        |at| put(at, "g", five("main")),
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    let (home, lane) = (&repo.home, &repo.lane);
    for (name, on_disk) in [("f é", "other"), ("g", "disk")] {
        type_into(home, lane, name, &five("typed"))?;
        // Written by somebody else since, so the words typed clash with it.
        put(lane, name, five(on_disk))?;
        let clash = repo.settle(name, SettleAsk::Start { again: false })?;
        assert_eq!(yi_types::settle::left(&clash.pieces), 1);
    }
    let shown = changes(home, lane, &[], None);
    let marked: Vec<_> = shown
        .files
        .iter()
        .map(|file| (&*file.path, file.unsaved))
        .collect();
    assert_eq!(marked, [("f é", true), ("g", true)]);
    let made = commit_all(&repo.home, lane)?;
    assert!(made.sha.is_some() && made.refused.is_none(), "{made:?}");
    for (name, on_disk) in [("f é", "other"), ("g", "disk")] {
        let committed = git(lane, &["show", &format!("HEAD:{name}")])?;
        assert_eq!(committed, five(on_disk).trim_end());
        let clash = repo.settle(name, SettleAsk::Start { again: false })?;
        assert_eq!(yi_types::settle::left(&clash.pieces), 1, "{name}");
        let kept = draft(home, lane, name, DraftAsk::Open)?;
        assert!(kept.dirty, "{name}: the words are gone");
    }
    Ok(())
}

/// Dies with a merge finished over a commit its person made in Yi while answering, or with the
/// answers lost to that commit.
#[test]
fn a_commit_made_while_clashes_are_open_is_merged_too() -> TestResult {
    let Some(repo) = bringing("cat")? else {
        return Ok(());
    };
    put(&repo.lane, "new é.txt", "mine\n")?;
    let made = commit_all(&repo.home, &repo.lane)?;
    assert!(made.sha.is_some(), "{made:?}");
    let told = repo.bring(BringAsk::Finish)?;
    assert_eq!(
        told.said.as_deref(),
        Some("This chat got a new commit meanwhile. Look once more, then finish.")
    );
    assert!(told.files.iter().all(|file| file.left == 0), "{told:?}");
    assert!(!repo.bring(BringAsk::Finish)?.active);
    assert_eq!(
        std::fs::read_to_string(repo.lane.join("new é.txt"))?,
        "mine\n"
    );
    let subjects = git(&repo.lane, &["log", "--format=%s", "-3", "--first-parent"])?;
    assert!(subjects.contains("by hand 日本"), "{subjects}");
    Ok(())
}

/// Dies when a merge git cannot make by itself, though it names no file for it, is committed to the
/// project folder or begun in a chat: a folder main split in two, and a new file in it here.
#[test]
fn a_merge_git_refuses_without_naming_a_file_is_not_made() -> TestResult {
    let file = |at: &Path, name: &str| -> TestResult {
        let at = at.join(name);
        std::fs::create_dir_all(at.parent().ok_or("no folder")?)?;
        Ok(std::fs::write(&at, format!("{name}\n").repeat(20))?)
    };
    let names = ["süd/1", "süd/2", "süd/3", "süd/4"];
    let repo = Repo::of(
        |at| names.iter().try_for_each(|name| file(at, name)),
        |at| file(at, "süd/neu"),
        |at| {
            for (name, to) in names.iter().zip(["y", "y", "z", "z"]) {
                std::fs::create_dir_all(at.join(to))?;
                git(at, &["mv", name, to])?;
            }
            Ok(())
        },
    )?;
    if !brings(&repo)? {
        return Ok(());
    }
    // A second git, asked to make it in the folder, would look into this one.
    let ran = plant_nested(&repo.project)?;
    git(&repo.project, &["commit", "-qm", "a repository inside"])?;
    let heads = || -> Result<_, Box<dyn std::error::Error>> {
        let head = ["rev-parse", "HEAD"];
        Ok((git(&repo.project, &head)?, git(&repo.lane, &head)?))
    };
    let was = heads()?;
    for ask in ["dry", "merge"] {
        let merged = merge(&repo, ask);
        let why = merged.refused.or(merged.said).ok_or("nothing was said")?;
        assert!(why.contains("CONFLICT (directory rename split)"), "{why}");
        assert_eq!(heads()?, was, "{why}");
        assert!(!ran.exists(), "{ask} went into the repository inside");
    }
    for at in [&repo.project, &repo.lane] {
        let status = ["status", "--porcelain", "--ignore-submodules=all"];
        assert_eq!(git(at, &status)?, "");
    }
    let begun = repo.bring(BringAsk::Start)?;
    let why = begun.refused.ok_or("the merge began")?;
    assert!(why.contains("CONFLICT (directory rename split)"), "{why}");
    assert!(!repo.bring(BringAsk::Look)?.active);
    assert_eq!(heads()?, was);
    Ok(())
}
