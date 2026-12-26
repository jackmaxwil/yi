//! A file's timeline in the terminal: the console's own reducer over what the host's timeline of
//! a real folder answers, and the built console against `yi serve`.
use std::error::Error;
use std::rc::Rc;

use serde_json::{Value, json};

use crate::acp_protocol::git_in;
use crate::console_editor::{Desk, Drive, NEW, served};

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "limit.rs";
const ONE: &str = "fn limit() {\n    // 日本\n}\n";

fn commit(desk: &Desk, text: Option<&str>, says: &str) -> TestResult {
    let (root, file) = (desk.root(), desk.root().join(FILE));
    match text {
        Some(text) => std::fs::write(file, text)?,
        None => std::fs::remove_file(file)?,
    }
    git_in(&root, &["add", "-A"])?;
    let who = [
        "-c",
        "user.name=Ada",
        "-c",
        "user.email=ada@example.invalid",
    ];
    git_in(&root, &[&who[..], &["commit", "-qm", says]].concat())?;
    Ok(())
}

/// A folder under git whose file changed in each of `texts`, the console open on it.
fn desk(texts: &[Option<&str>]) -> Result<Desk, Box<dyn Error>> {
    let desk = Desk::new(ONE)?;
    git_in(&desk.root(), &["init", "-q", "-b", "main"])?;
    for (at, text) in texts.iter().enumerate() {
        commit(&desk, *text, &format!("Change {at}"))?;
    }
    Ok(desk)
}

fn has(rows: &[String], needle: &str) -> bool {
    rows.iter().any(|row| row.contains(needle))
}

/// Dies with a timeline that lists nothing, shows another row's change than the one picked, or
/// restores by any way but the draft an undo takes back.
#[test]
fn a_version_picked_in_the_timeline_goes_back_into_the_editor() -> TestResult {
    let two = ONE.replace("limit()", "limit(n: u32)");
    let three = two.replace("}\n", "    n\n}\n");
    let mut desk = desk(&[Some(ONE), Some(&two), Some(&three)])?;
    desk.show(FILE)?;
    desk.rest()?;
    desk.play("key alt-z\nkey alt-h")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert_eq!(rows[0], "✎ limit.rs · timeline");
    let (left, right) = rows[2].split_once('│').ok_or("a list beside a change")?;
    assert!(
        left.starts_with("◆ Change 2") && left.trim_end().ends_with("+1 −0"),
        "{left}"
    );
    assert_eq!(right.trim(), "Change 2");
    assert!(rows[3].contains(" ago · Ada") && rows[3].contains("What this change did"));
    assert!(
        has(&rows, "+  3 │     n") && !has(&rows, "+  1 │"),
        "{rows:#?}"
    );
    assert!(has(
        &rows,
        "↵ restore this version   b restore the one before   c compare with the file now"
    ));
    desk.play("key down\nkey down")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(
        has(&rows, "+  1 │ fn limit() {"),
        "the first change made the file: {rows:#?}"
    );
    desk.play("type c")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(has(&rows, "− is that version, + is the file now"));
    assert!(
        has(&rows, "+    │ fn limit(n: u32) {") && has(&rows, "+  3 │     n"),
        "{rows:#?}"
    );
    desk.play("key enter")?;
    desk.rest()?;
    assert_eq!(desk.text()?, ONE);
    assert_eq!(desk.file()?, three, "a restore writes no file");
    assert!(
        desk.says()
            .starts_with("that version is in the editor, not saved yet")
    );
    desk.rest()?;
    let rows = desk.rows()?;
    assert_eq!(rows[0], "✎ limit.rs ● unsaved · kept safe just now");
    desk.play("key ctrl-z")?;
    desk.rest()?;
    assert_eq!(desk.text()?, three, "undo takes it back out");
    desk.play("key ctrl-r\nkey ctrl-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, ONE);
    Ok(())
}

/// Dies with a commit that renamed the file not in its timeline, or without the name it had.
#[test]
fn a_commit_that_renamed_the_file_names_what_it_was() -> TestResult {
    let mut desk = desk(&[Some(ONE)])?;
    let old = "旧 limits of every caller.rs";
    let says = |words| {
        let who = [
            "-c",
            "user.name=Ada",
            "-c",
            "user.email=ada@example.invalid",
        ];
        git_in(&desk.root(), &["add", "-A"])?;
        git_in(
            &desk.root(),
            &[&who[..], &["commit", "-qm", words]].concat(),
        )
    };
    std::fs::rename(desk.root().join(FILE), desk.root().join(old))?;
    says("Name it for its callers")?;
    std::fs::rename(desk.root().join(old), desk.root().join(FILE))?;
    says("Name it back")?;
    desk.show(FILE)?;
    desk.rest()?;
    desk.play("key alt-z\nkey alt-h")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(rows[2].starts_with("◆ Name it back"), "{rows:#?}");
    assert!(
        rows[3].contains(" ago · Ada · renamed from 旧"),
        "{rows:#?}"
    );
    assert!(
        has(&rows, &format!("Renamed from {old}")) && has(&rows, "The two are the same"),
        "{rows:#?}"
    );
    assert!(has(&rows, "◆ Change 0"), "{rows:#?}");
    Ok(())
}

/// Dies with a deleted file out of reach, or brought back by anything but a save.
#[test]
fn a_deleted_file_comes_back_from_its_timeline() -> TestResult {
    let mut desk = desk(&[Some(ONE), None])?;
    let path = desk.root().join(FILE).display().to_string();
    desk.play(&format!("key alt-/\ntype t {path}\nkey enter"))?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(has(&rows, "Read-only: this file is gone"), "{rows:#?}");
    assert!(
        has(&rows, "◆ Change 1") && has(&rows, "-  2 │     // 日本"),
        "{rows:#?}"
    );
    assert!(has(&rows, "↵ bring the file back"));
    desk.play("key enter")?;
    desk.rest()?;
    assert_eq!(desk.text()?, ONE);
    assert!(!desk.root().join(FILE).exists());
    desk.play("key ctrl-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, ONE);

    // Deleted again with its text still on screen: the same text goes back all the same.
    std::fs::remove_file(desk.root().join(FILE))?;
    desk.stir()?;
    desk.rest()?;
    desk.play("key alt-h")?;
    desk.rest()?;
    desk.held = true;
    desk.play("key enter")?;
    desk.rest()?;
    // Shown as unsaved at once, before the host answers.
    let rows = desk.rows()?;
    assert!(
        has(&rows, "✎ limit.rs ●") && has(&rows, "1▎fn limit() {"),
        "{rows:#?}"
    );
    desk.held = false;
    desk.rest()?;
    assert!(desk.says().starts_with("that version is in the editor"));
    desk.play("key ctrl-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, ONE);
    Ok(())
}

/// Dies with an older server's timeline a blank pane or a raw error, or with the editor lost to it.
#[test]
fn an_older_server_says_so_and_the_file_stays() -> TestResult {
    let mut desk = desk(&[Some(ONE)])?;
    desk.show(FILE)?;
    desk.rest()?;
    desk.refusal = Some("unknown method: _yi/history");
    desk.play("key alt-h")?;
    desk.rest()?;
    let rows = desk.rows()?;
    let older = "this Yi server is older and keeps no timeline to show; restart it";
    assert_eq!(rows[2], older);
    let asked = desk.looks.len();
    desk.rest()?;
    assert_eq!(
        desk.looks.len(),
        asked,
        "a refused list is not asked for again and again"
    );
    desk.play("key esc")?;
    assert_eq!(desk.rows()?[2], "1 fn limit() {");
    desk.play("key alt-l")?;
    desk.rest()?;
    assert!(has(&desk.rows()?, &format!("line 1 {older}")));
    Ok(())
}

/// Dies with a line's writer asked for by the number the typed text gives it, or with a line typed
/// since said to be another's.
#[test]
fn a_line_says_who_wrote_it_and_an_unsaved_one_is_yours() -> TestResult {
    let mut desk = desk(&[Some(ONE)])?;
    std::fs::write(desk.root().join(FILE), ONE.replace("limit", "outside"))?;
    desk.show(FILE)?;
    desk.rest()?;
    desk.play("type // mine\nkey enter\nkey up\nkey alt-l")?;
    desk.rest()?;
    assert_eq!(desk.says(), "line 1: yours, not saved yet");
    assert_eq!(desk.looks.len(), 0);
    desk.play("key down\nkey alt-l")?;
    desk.rest()?;
    let asked: Vec<&Value> = desk
        .looks
        .iter()
        .map(|ask| &ask["params"]["lines"])
        .collect();
    assert_eq!(
        asked,
        [&json!([1])],
        "the line as the file on disk numbers it"
    );
    let rows = desk.rows()?;
    assert!(
        has(&rows, "line 2 Changed outside Yi and not committed yet"),
        "{rows:#?}"
    );
    desk.play("type x")?;
    assert!(
        !has(&desk.rows()?, "Changed outside Yi"),
        "said of a line that moved"
    );
    Ok(())
}

/// Dies with a page's cut unsaid or its next page unreachable: 51 changes, one past a page.
#[test]
fn a_long_past_names_its_cut_and_goes_on_past_the_last_row() -> TestResult {
    let texts: Vec<String> = (0..51).map(|n| format!("{n}\n")).collect();
    let texts: Vec<Option<&str>> = texts.iter().map(|text| Some(text.as_str())).collect();
    let mut desk = desk(&texts)?;
    desk.show(FILE)?;
    desk.play("key alt-h")?;
    desk.rest()?;
    let cut = "50 of 51 changes listed, 50 a page (HISTORY_PAGE)";
    assert!(!has(&desk.rows()?, cut), "said beside the last row");
    desk.play(&"key down\n".repeat(49))?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(has(&rows, "◆ Change 1 ") && !has(&rows, "◆ Change 0 "));
    let said = rows.join(" ").replace("│", " ");
    let said: Vec<&str> = said.split_whitespace().collect();
    assert!(said.join(" ").contains("50 of 51 changes"), "{rows:#?}");
    desk.play("key down")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(
        has(&rows, "◆ Change 0 ") && has(&rows, "+  1 │ 0"),
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with the built console unable to show a real past: a save made in it, the turn Yi took,
/// and the file as it was before, put back and saved.
#[test]
fn the_built_console_restores_what_a_save_replaced() -> TestResult {
    let (dir, _daemon, socket) = served("yi-console-timeline")?;
    let script = "wait-frame 9000 !read-only\ntype // mine é\nkey enter\nwait-frame 9000 kept safe\n\
                  cmd-s\nwait-frame 9000 saved limit.rs\nkey alt-h\n\
                  wait-frame 9000 Saved in an editor\nwait-frame 9000 // mine é\ntype c\n\
                  wait-frame 9000 The two are the same\ntype b\n\
                  wait-frame 9000 that version is in the editor\ncmd-s\n\
                  wait-frame 9000 !unsaved\nwait 300\nquit";
    let first = Drive::start(&dir, &socket, "first", NEW, script)?;
    let row = first.row("Saved in an editor")?;
    assert!(row.contains("+1 −0"), "{row}");
    first.row("+  1 │ // mine é")?;
    first.finish()?;
    let file = std::fs::read_to_string(dir.join("repo/src/limit.rs"))?;
    assert!(
        !file.contains("mine") && file.contains("fn limit()"),
        "{file}"
    );
    Ok(())
}

/// Dies with an undo after a restore stopping half way through it, or short of the words that
/// were there before: 60 edits are more than the text area kept, and one restore two of them.
#[test]
fn undo_past_a_restore_gives_back_the_unsaved_words_whole() -> TestResult {
    let mut desk = desk(&[Some(ONE), Some("alpha\nbeta\n")])?;
    desk.show(FILE)?;
    desk.rest()?;
    desk.play("type mine ")?;
    let typed = desk.text()?;
    desk.play("key alt-h")?;
    desk.rest()?;
    desk.play("key down\nkey enter")?;
    desk.rest()?;
    assert_eq!(desk.text()?, ONE);
    desk.play(&"type x\n".repeat(60))?;
    let after = desk.text()?;
    for _ in 0..60 {
        desk.play("key ctrl-z")?;
        let now = desk.text()?;
        assert!(now.ends_with(ONE), "each undo takes back one edit: {now:?}");
    }
    assert_eq!(desk.text()?, ONE);
    desk.play("key ctrl-z")?;
    assert_eq!(desk.text()?, typed, "then the restore, as one");
    desk.play("key ctrl-r")?;
    assert_eq!(desk.text()?, ONE);
    desk.play(&"key ctrl-r\n".repeat(60))?;
    assert_eq!(desk.text()?, after);
    desk.play(&"key ctrl-z\n".repeat(61))?;
    assert_eq!(desk.text()?, typed);
    desk.play("type y\nkey ctrl-r")?;
    assert!(desk.text()?.contains("alpha"), "a new edit drops the redo");
    Ok(())
}

/// Dies with a restore refused in silence, or a list a busy server turned away never asked again.
#[test]
fn a_refused_restore_says_why_and_a_busy_server_is_asked_again() -> TestResult {
    let mut desk = desk(&[Some(ONE)])?;
    std::fs::write(desk.root().join(FILE), "a\0b")?;
    let path = desk.root().join(FILE).display().to_string();
    desk.busy = true;
    desk.play(&format!("key alt-/\ntype t {path}\nkey enter"))?;
    desk.rest()?;
    assert_eq!(desk.looks.len(), 1);
    assert!(has(&desk.rows()?, "Reading what changed this file"));
    desk.busy = false;
    let begun = std::time::Instant::now();
    while !has(&desk.rows()?, "◆ Change 0") {
        assert!(begun.elapsed().as_secs() < 20, "{:#?}", desk.rows()?);
        desk.rest()?;
    }
    desk.play("key enter")?;
    desk.rest()?;
    let why = "this file only shows here: this file is not UTF-8 text";
    assert!(desk.says().starts_with(why), "{}", desk.says());
    Ok(())
}

/// Dies with a version put back made no step of the undo in the app that did it, one of another
/// app's undo, or a line put in since going with it.
#[test]
fn a_restore_is_undone_where_it_was_made_and_leaves_what_came_since() -> TestResult {
    let two = "fn limit(n: u32) {\n    // 日本\n    n\n}\n";
    let mut left = desk(&[Some(ONE), Some(two)])?;
    let mut right = Desk::join(Rc::clone(&left.dir), "two.sock")?;
    for desk in [&mut left, &mut right] {
        desk.show(FILE)?;
        desk.rest()?;
    }
    left.play("key alt-h")?;
    left.rest()?;
    left.play("key down\nkey enter")?;
    left.rest()?;
    assert_eq!(left.text()?, ONE);
    // The version came with that answer; the edit it makes goes out after the pause.
    left.rest()?;
    right.stir()?;
    assert_eq!(right.text()?, ONE);
    right.play("cmd-u")?;
    assert_eq!(
        (right.text()?.as_str(), &*right.says()),
        (ONE, "nothing to undo")
    );
    right.play("key down\nkey end\ntype  theirs")?;
    right.rest()?;
    left.stir()?;
    left.play("cmd-u")?;
    assert_eq!(left.text()?, two.replace("日本", "日本 theirs"));
    Ok(())
}
