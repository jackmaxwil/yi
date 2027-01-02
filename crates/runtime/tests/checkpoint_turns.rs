//! Turns as a picker reads them: the pairing rule, the anchor, the preview and the scope.
use crate::undo_to::{Run, prompts, session};

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use yi_runtime::{Scope, UndoOutcome};
use yi_session::lock_session;
use yi_types::checkpoint::{CheckpointAt, CheckpointData};

type TestResult = Result<(), Box<dyn Error>>;

fn leaf(run: &Run) -> Result<Option<String>, Box<dyn Error>> {
    Ok(lock_session(&run.store()).leaf_id("main")?)
}

/// Whether the lane still reaches `id`: a conversation rewind leaves it behind.
fn on_branch(run: &Run, id: &str) -> bool {
    lock_session(&run.store())
        .find_entries_on_branch(
            "main",
            &yi_session::EntryQuery {
                order: yi_session::EntryOrder::OldestFirst,
                ..yi_session::EntryQuery::default()
            },
            &yi_session::BranchBounds::default(),
        )
        .unwrap_or_default()
        .iter()
        .any(|entry| entry.id() == id)
}

fn file(run: &Run, name: &str) -> Option<String> {
    std::fs::read_to_string(run.project.join(name)).ok()
}

fn preview(run: &Run, entry: &str) -> Result<Vec<yi_tools::Change>, String> {
    yi_runtime::preview(&run.store(), &run.project, &run.home, entry)
}

fn named(changes: &[yi_tools::Change]) -> Vec<(String, yi_tools::ChangeKind)> {
    let mut named: Vec<(String, yi_tools::ChangeKind)> = changes
        .iter()
        .map(|change| (change.path.display().to_string(), change.kind))
        .collect();
    named.sort_by(|left, right| left.0.cmp(&right.0));
    named
}

/// Dies with a turn that absorbed its neighbour's end: the preview would then name another
/// turn's files, which is what the whole pairing rule is for.
#[tokio::test]
async fn a_turn_pairs_its_start_with_the_end_recorded_before_the_next_start() -> TestResult {
    let run = session(&["file-0.txt", "file-1.txt", "file-2.txt"]).await?;
    for n in 0..3 {
        run.turn(&format!("file-{n}.txt"), n + 1).await?;
    }
    let turns = yi_runtime::turns(&run.store());
    assert_eq!(turns.len(), 3, "one turn per start");
    for (n, turn) in turns.iter().enumerate() {
        assert_eq!(turn.index, n + 1);
        assert_eq!(turn.start.at, CheckpointAt::TurnStart);
        assert_eq!(
            turn.end.as_ref().map(|end| end.at.clone()),
            Some(CheckpointAt::TurnEnd),
            "turn {} is open",
            turn.index
        );
        assert_ne!(
            turn.start.tree,
            turn.end
                .as_ref()
                .map(|end| end.tree.clone())
                .unwrap_or_default(),
            "turn {} moved nothing",
            turn.index
        );
    }
    for pair in turns.windows(2) {
        assert_eq!(
            pair[0].end.as_ref().map(|end| end.tree.as_str()),
            Some(pair[1].start.tree.as_str()),
            "turn {} took another turn's end",
            pair[0].index
        );
    }
    let ids: Vec<&str> = turns.iter().map(|turn| turn.entry_id.as_str()).collect();
    assert_eq!(
        ids,
        prompts(&run.store())?
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(turns[1].prompt.as_deref(), Some("write file-1.txt"));
    Ok(())
}

/// Dies with an anchor read after the lane moved: it would name the abandoned leaf, or the leaf
/// the session reached later, instead of the one the turn was recorded beside.
#[tokio::test]
async fn the_anchor_names_the_lane_at_capture_time() -> TestResult {
    let run = session(&["file-0.txt", "file-1.txt", "file-2.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    run.turn("file-1.txt", 2).await?;
    let abandoned = leaf(&run)?.ok_or("no leaf after two turns")?;
    let second = prompts(&run.store())?
        .get(1)
        .cloned()
        .ok_or("no second prompt")?;
    yi_runtime::rewind_to(&run.session, &second)?;
    assert!(!on_branch(&run, &abandoned), "the rewind abandoned nothing");
    run.turn("file-2.txt", 3).await?;
    let last = yi_runtime::turns(&run.store())
        .into_iter()
        .next_back()
        .ok_or("no turn")?;
    let anchor = last.leaf.clone().ok_or("the turn recorded no anchor")?;
    assert_ne!(anchor, abandoned, "the anchor names the abandoned leaf");
    assert!(on_branch(&run, &anchor), "the anchor left the branch");
    assert_ne!(
        Some(anchor),
        leaf(&run)?,
        "the anchor is the lane's later leaf, not the one capture saw"
    );
    Ok(())
}

/// Dies with an `Undo` record listed as a turn: the picker would offer the user their own redo,
/// and the second undo would stop being one.
#[tokio::test]
async fn an_undo_record_is_not_a_turn_and_the_second_undo_is_a_redo() -> TestResult {
    let run = session(&["file-0.txt", "file-1.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    run.turn("file-1.txt", 2).await?;
    assert_eq!(yi_runtime::turns(&run.store()).len(), 2);
    let UndoOutcome::Restored { .. } = yi_runtime::undo(&run.store(), &run.project, &run.home)
    else {
        return Err("the first undo restored nothing".into());
    };
    assert_eq!(file(&run, "file-1.txt"), None, "turn two's file went back");
    let listed = yi_runtime::turns(&run.store());
    assert_eq!(listed.len(), 2, "the undo record was listed as a turn");
    assert!(
        listed
            .iter()
            .all(|turn| turn.start.at == CheckpointAt::TurnStart),
        "a row carried another `at`"
    );
    let UndoOutcome::Restored { .. } = yi_runtime::undo(&run.store(), &run.project, &run.home)
    else {
        return Err("the second undo was not a redo".into());
    };
    assert_eq!(file(&run, "file-1.txt").as_deref(), Some("file-1.txt\n"));
    assert_eq!(file(&run, "file-0.txt").as_deref(), Some("file-0.txt\n"));
    Ok(())
}

/// Dies with a files-only restore that rewound the conversation, or that is not itself undoable:
/// the later turns' files would be indistinguishable from the user's own edits.
#[tokio::test]
async fn a_files_only_restore_moves_the_tree_and_leaves_the_lane_where_it_was() -> TestResult {
    let run = session(&["file-0.txt", "file-1.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    run.turn("file-1.txt", 2).await?;
    let second = prompts(&run.store())?
        .get(1)
        .cloned()
        .ok_or("no second prompt")?;
    let before = leaf(&run)?.ok_or("no leaf after two turns")?;
    let previewed = preview(&run, &second)?;
    let UndoOutcome::Restored { changes, scope, .. } =
        yi_runtime::restore_files(&run.store(), &second, &run.project, &run.home)
    else {
        return Err("the files-only restore restored nothing".into());
    };
    assert_eq!(scope, Scope::Files);
    assert_eq!(named(&previewed), named(&changes), "the preview diverged");
    assert!(
        changes
            .iter()
            .any(|change| change.path == Path::new("file-1.txt"))
    );
    assert_eq!(file(&run, "file-1.txt"), None, "turn two's file went back");
    assert!(on_branch(&run, &before), "the conversation left {before}");
    assert_eq!(
        yi_runtime::turns(&run.store()).len(),
        2,
        "the conversation moved"
    );
    let UndoOutcome::Restored { .. } = yi_runtime::undo(&run.store(), &run.project, &run.home)
    else {
        return Err("the files-only restore was not undoable".into());
    };
    assert_eq!(file(&run, "file-1.txt").as_deref(), Some("file-1.txt\n"));
    assert_eq!(file(&run, "file-0.txt").as_deref(), Some("file-0.txt\n"));
    Ok(())
}

/// Dies with a half-act: a files step that could not run must not be followed by a conversation
/// rewind, or the turns behind it are unreachable while their files are still on disk.
#[tokio::test]
async fn a_failed_files_step_leaves_the_conversation_where_it_was() -> TestResult {
    let run = session(&["file-0.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    let missing = "0123456789abcdef0123456789abcdef01234567";
    lock_session(&run.store()).append_custom_record(&CheckpointData {
        tree: missing.to_owned(),
        at: CheckpointAt::TurnEnd,
        after: None,
        leaf: None,
        root: None,
        steps_off: None,
    })?;
    let first = prompts(&run.store())?
        .first()
        .cloned()
        .ok_or("no first prompt")?;
    let rewound = Arc::new(AtomicBool::new(false));
    let called = Arc::clone(&rewound);
    let outcome = yi_runtime::restore_scoped(
        &run.store(),
        &first,
        &run.project,
        &run.home,
        Scope::Both,
        move || {
            called.store(true, Ordering::SeqCst);
            Ok(())
        },
    );
    let UndoOutcome::Failed(why) = outcome else {
        return Err("a files step that could not run reported success".into());
    };
    assert!(why.contains("not in the checkpoint store"), "{why}");
    assert!(
        !rewound.load(Ordering::SeqCst),
        "the conversation rewound over files that never moved"
    );
    assert_eq!(file(&run, "file-0.txt").as_deref(), Some("file-0.txt\n"));
    Ok(())
}

/// Dies with a preview computed from an unpaired start: an open turn has no end tree, so what it
/// would move cannot be known, and a list of guesses is worse than the refusal.
#[tokio::test]
async fn an_open_turn_previews_nothing_and_says_why() -> TestResult {
    let run = session(&["file-0.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    let open = lock_session(&run.store()).append_custom_record(&CheckpointData {
        tree: "051352c84799038bea532a5861204be0ffb3c3c5".to_owned(),
        at: CheckpointAt::TurnStart,
        after: None,
        leaf: None,
        root: None,
        steps_off: None,
    })?;
    let turns = yi_runtime::turns(&run.store());
    assert_eq!(turns.len(), 2, "the open start is a turn of its own");
    let last = turns.last().ok_or("no open turn")?;
    assert!(last.end.is_none(), "the open turn took an end");
    assert_eq!(last.entry_id, open, "the open turn named another message");
    let Err(why) = preview(&run, &open) else {
        return Err("an open turn previewed".into());
    };
    assert!(
        why.contains("not in the checkpoint store") && why.contains("nothing was restored"),
        "{why}"
    );
    Ok(())
}

/// Dies with a store no capture can use saying nothing: the user learns of it at their undo.
#[tokio::test]
async fn a_checkpoint_that_cannot_be_taken_is_told_once() -> TestResult {
    let run = session(&["file-0.txt", "file-1.txt", "file-2.txt"]).await?;
    run.turn("file-0.txt", 1).await?;
    let store = std::fs::read_dir(run.home.join(".yi/checkpoints"))?
        .next()
        .ok_or("no store")??
        .path();
    for entry in std::fs::read_dir(&store)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with("index") && !name.contains(".lock") {
            std::fs::write(store.join(format!("{name}.lock")), "")?;
        }
    }
    for n in 1..3 {
        run.session.prompt(&format!("write file-{n}.txt"))?;
        run.session.wait_idle().await;
    }
    let told = crate::undo_to::tool_results(&run.store())?;
    let told: Vec<&String> = (told.iter())
        .filter(|text| text.contains("no checkpoint was taken") && text.contains(".lock"))
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    Ok(())
}
