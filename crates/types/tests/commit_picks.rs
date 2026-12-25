//! The ticks every app keeps over `_yi/changes`: what a press sends to `_yi/commit`.

use yi_types::commit::{ChangedFile, ChangesResult, FileState, Picks, PushStep, PushTo, Tick};

/// Two pieces, their first changed lines past the context, one of them only a removal.
const PATCH: &str = "diff --git a/ü.rs b/ü.rs\n--- a/ü.rs\n+++ b/ü.rs\n@@ -20,3 +20,4 @@ fn 日本() {\n one\n two\n+-- three\n four\n@@ -40,3 +41,2 @@\n a\n-++ b\n c\n";

fn files() -> Vec<ChangedFile> {
    let file = |path: &str, hunks: &[&str]| ChangedFile {
        path: path.to_owned(),
        id: format!("whole {path}"),
        added: 1,
        removed: 1,
        hunks: hunks.iter().map(|id| (*id).to_owned()).collect(),
        ..ChangedFile::default()
    };
    vec![
        ChangedFile {
            patch: PATCH.to_owned(),
            ..file("ü.rs", &["one", "two"])
        },
        ChangedFile {
            state: FileState::New,
            ..file("new", &[])
        },
        ChangedFile {
            editing: true,
            ..file("yis", &["three"])
        },
        ChangedFile {
            fixed: true,
            ..file("module", &[])
        },
    ]
}

/// Dies when a file Yi is still editing goes with a commit nobody ticked it for, a part of a file
/// is sent as all of it, or a piece that appears after a person chose is taken for them.
#[test]
fn a_person_who_ticked_sends_what_they_ticked_and_nothing_since() {
    let files = files();
    let mut picks = Picks::default();
    let sent = |picks: &Picks, files: &[ChangedFile]| -> Vec<(String, usize)> {
        let pieces = picks.pieces(files);
        pieces
            .into_iter()
            .map(|piece| (piece.path, piece.hunks.len()))
            .collect()
    };
    let one = |path: &str, hunks: usize| (path.to_owned(), hunks);
    assert_eq!(sent(&picks, &files), [one("ü.rs", 0), one("new", 0)]);
    picks.toggle_hunk(&files, "ü.rs", "two");
    assert_eq!(sent(&picks, &files), [one("ü.rs", 1), one("new", 0)]);
    let tally = picks.tally(&files);
    assert_eq!(
        (tally.pieces_line(), tally.files_line()),
        ("2 of 5 pieces".to_owned(), "2 files".to_owned())
    );
    assert_eq!((tally.added, tally.removed), (2, 1));
    let mut moved = files.clone();
    if let Some(file) = moved.first_mut() {
        file.hunks = vec!["one".to_owned(), "two again".to_owned(), "later".to_owned()];
        file.id = "moved".to_owned();
    }
    moved.push(ChangedFile {
        path: "after".to_owned(),
        id: "x".to_owned(),
        ..ChangedFile::default()
    });
    assert_eq!(sent(&picks, &moved), [one("ü.rs", 1), one("new", 0)]);
    picks.toggle_file(&files, "ü.rs");
    assert_eq!(sent(&picks, &files), [one("ü.rs", 0), one("new", 0)]);
    picks.toggle_file(&files, "ü.rs");
    picks.toggle_file(&files, "yis");
    picks.toggle_file(&files, "module");
    assert_eq!(sent(&picks, &files), [one("new", 0), one("yis", 0)]);
    picks.toggle_all(&files);
    assert_eq!(picks.pieces(&files).len(), 3);
    picks.toggle_all(&files);
    assert!(picks.pieces(&files).is_empty());
    assert!(files.iter().all(|file| picks.file(file) == Tick::Off));
}

/// Dies when a piece is named by a line of its context, or a removed line that starts with `--` or
/// an added one with `++` is read as the file's own header.
#[test]
fn a_piece_is_named_by_its_first_changed_line() {
    let files = files();
    let file = files.first().cloned().unwrap_or_default();
    assert_eq!(file.lines(), [22, 42]);
    assert_eq!(file.hunk_sums(), [(1, 0), (0, 1)]);
    let hunks = file.hunk_patches();
    assert_eq!(hunks.len(), 2);
    assert!(hunks.iter().all(|hunk| hunk.starts_with("@@ ")));
    assert_eq!(
        hunks.concat(),
        PATCH
            .split_once("ü.rs\n@@")
            .map(|(_, rest)| format!("@@{rest}"))
            .unwrap_or_default()
    );
}

/// Dies when an app says the work goes elsewhere than it does, or says nothing of a branch that
/// can go nowhere.
#[test]
fn where_a_push_goes_is_said_as_it_is() {
    let to = |remote: &str, branch: &str| PushTo {
        remote: remote.to_owned(),
        branch: branch.to_owned(),
        ..PushTo::default()
    };
    let asks = |to: PushTo| to.question();
    let far = "https://far.example/日本.git";
    for (to, question) in [
        (
            to("origin", "main"),
            "Push to origin/main? The project's work lands there.",
        ),
        (
            to("team/日本", "work"),
            "Push to team/日本/work? The project's work may land there.",
        ),
        (
            to(far, "work"),
            "Push to work at https://far.example/日本.git? The project's work may land there.",
        ),
        (
            to("../far.git", "master"),
            "Push to master at ../far.git? The project's work lands there.",
        ),
    ] {
        assert_eq!(asks(to), question);
    }
    let shown = |branch: Option<&str>, push: Option<PushTo>| {
        let branch = branch.map(str::to_owned);
        ChangesResult {
            branch,
            push,
            ..ChangesResult::default()
        }
        .place()
    };
    let ahead = |ahead, new| PushTo {
        ahead,
        new,
        ..to("origin", "wörk")
    };
    let none = "On no branch: a commit is kept, but there is nowhere to push it";
    assert_eq!(shown(None, None), none);
    assert_eq!(shown(Some("wörk"), None), "On wörk");
    for (push, said) in [
        (ahead(0, false), "On wörk · pushes to origin"),
        (
            ahead(1, true),
            "On wörk · pushes to origin, a new branch there · 1 commit not pushed",
        ),
        (
            ahead(2, false),
            "On wörk · pushes to origin · 2 commits not pushed",
        ),
        (to("fork", "日本"), "On wörk · pushes to fork/日本"),
        (
            to(far, "wörk"),
            "On wörk · pushes to https://far.example/日本.git",
        ),
    ] {
        assert_eq!(shown(Some("wörk"), Some(push)), said);
    }
}

/// Dies when the main branch is pushed on one press, or a press commits what was left out where
/// only a push was wanted.
#[test]
fn one_press_never_reaches_the_main_branch() {
    let to = |main, ahead| PushTo {
        main,
        ahead,
        ..PushTo::default()
    };
    for (to, sure, owed, picked, step) in [
        (to(true, 1), false, true, 0, PushStep::Ask),
        (to(true, 1), true, false, 0, PushStep::Push),
        (to(true, 0), true, false, 2, PushStep::Commit),
        (to(true, 0), true, true, 2, PushStep::Push),
        (to(false, 1), false, false, 0, PushStep::Push),
        (to(false, 1), false, false, 1, PushStep::Commit),
        (to(false, 0), false, false, 0, PushStep::Commit),
    ] {
        assert_eq!(
            to.step(sure, owed, picked),
            step,
            "{to:?} {sure} {owed} {picked}"
        );
    }
}
