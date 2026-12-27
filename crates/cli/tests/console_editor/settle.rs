//! Settling clashes in the console: one at a time in the editor, and a merge's from the review.
use super::*;
use crate::acp_protocol::git_in;
use crate::settle_wire::too_old;
use yi_types::settle::BringAsk;

const FAR: &str = "use std::time;\n// 日本 naïve\nconst LIMIT: u32 = 20;\n\n\n\n\n\n\n\n\n\nfn end() {}\nlet at = 1;\n";

/// A console whose file has three changes since: a clash on line 3, one on line 14, and one of the
/// file's own on line 1.
fn clashing() -> Result<Desk, Box<dyn Error>> {
    let mut desk = Desk::open(FAR)?;
    desk.play("key down\nkey down\ntype /*é*/")?;
    for _ in 0..11 {
        desk.play("key down")?;
    }
    desk.play("key home\ntype /*é*/")?;
    desk.rest()?;
    let theirs = FAR.replace("= 20", "= 25").replace("= 1", "= 2");
    desk.rewrite(&theirs.replace("time", "io"))?;
    desk.pause()?;
    desk.play("key enter")?;
    desk.rest()?;
    Ok(desk)
}

fn row<'a>(rows: &'a [String], needle: &str) -> Result<&'a str, String> {
    let found = rows.iter().find(|row| row.contains(needle));
    found
        .map(String::as_str)
        .ok_or_else(|| format!("no row holds {needle:?} in {rows:#?}"))
}

/// Dies with a clash settled by the wrong text, a key that answers the one just settled again, a
/// save let through with one open, or the change nobody clashed over lost.
#[test]
fn clashes_are_settled_one_at_a_time_and_then_saved() -> TestResult {
    let mut desk = clashing()?;
    let rows = desk.rows()?;
    assert!(rows[0].ends_with("clash 1 of 2 · 0 settled"), "{}", rows[0]);
    assert_eq!(
        row(&rows, "line 1 ")?,
        "✓ line 1   only the file changed it, already in"
    );
    row(&rows, "● line 3   pick one  was const LIMIT: u32 = 20;")?;
    row(&rows, " 1  Yours ")?;
    row(&rows, " 2  The file's ")?;
    row(&rows, "2 left before you can save")?;
    desk.play("cmd-s")?;
    desk.rest()?;
    assert!(
        desk.file()?
            .contains("use std::io;\n// 日本 naïve\nconst LIMIT: u32 = 25;"),
        "nothing written"
    );
    desk.play("type 1")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(rows[0].ends_with("clash 2 of 2 · 1 settled"), "{}", rows[0]);
    row(&rows, "✓ line 3   yours kept  /*é*/const LIMIT: u32 = 20;")?;
    desk.play("key pagedown")?;
    row(&desk.rows()?, "14   press 1, 2, 3 or 4")?;
    desk.play("type 3")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(rows[0].ends_with("all settled"), "{}", rows[0]);
    row(
        &rows,
        "Nothing left to settle. Check the result, then save.",
    )?;
    // Going back over one that is settled changes the answer it had.
    desk.play("type N2")?;
    desk.rest()?;
    row(
        &desk.rows()?,
        "✓ line 3       the file's kept  const LIMIT: u32 = 25;",
    )?;
    desk.play("cmd-s")?;
    desk.rest()?;
    desk.rest()?;
    let saved = FAR
        .replace("time", "io")
        .replace("= 20", "= 25")
        .replace("let at = 1;", "/*é*/let at = 1;\nlet at = 2;");
    assert_eq!(desk.file()?, saved);
    assert_eq!(desk.text()?, saved, "the text is up again");
    Ok(())
}

/// Dies with the person's own words lost, or with the keys that write them read as answers.
#[test]
fn a_clash_is_settled_with_words_typed_for_it() -> TestResult {
    let mut desk = clashing()?;
    desk.play("type e")?;
    desk.rest()?;
    assert_eq!(desk.bar()?, "● Your own words for this clash go here.");
    desk.play("type /*12*/")?;
    desk.rest()?;
    desk.play("key esc")?;
    desk.rest()?;
    let rows = desk.rows()?;
    row(
        &rows,
        "✓ line 3   your own words  /*12*//*é*/const LIMIT: u32 = 20;",
    )?;
    row(&rows, "1 left before you can save")?;
    Ok(())
}

/// Dies with a clash called settled by looking at it in the text, or no way to keep neither side.
#[test]
fn a_clash_stays_open_until_words_come_and_neither_is_a_press() -> TestResult {
    let mut desk = clashing()?;
    desk.play("type e")?;
    desk.rest()?;
    desk.play("key esc")?;
    desk.rest()?;
    row(&desk.rows()?, "2 left before you can save")?;
    desk.play("type 4")?;
    desk.rest()?;
    let rows = desk.rows()?;
    row(&rows, "✓ line 3   neither kept")?;
    row(&rows, "1 left before you can save")?;
    desk.play("type 1")?;
    desk.rest()?;
    desk.play("cmd-s")?;
    desk.rest()?;
    desk.rest()?;
    assert!(!desk.file()?.contains("LIMIT"), "{}", desk.file()?);
    Ok(())
}

/// Dies with an answer lost to a look at the file's timeline, or a version put over a clash that
/// is still open.
#[test]
fn the_timeline_shows_over_the_clashes_and_changes_none() -> TestResult {
    let mut desk = clashing()?;
    git_in(&desk.root(), &["init", "-q", "-b", "main"])?;
    git_in(&desk.root(), &["add", "."])?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    git_in(
        &desk.root(),
        &[&who[..], &["commit", "-qm", "Work"]].concat(),
    )?;
    desk.play("type 1")?;
    desk.rest()?;
    desk.play("key alt-h")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(rows[0].contains("· timeline"), "{}", rows[0]);
    row(&rows, "◆ Work")?;
    desk.play("key enter")?;
    desk.rest()?;
    let why = "This file changed under your text. Settle that first, then go back to a version.";
    assert_eq!(desk.says(), why);
    desk.play("key esc")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert!(rows[0].ends_with("clash 2 of 2 · 1 settled"), "{}", rows[0]);
    row(&rows, "✓ line 3   yours kept  /*é*/const LIMIT: u32 = 20;")?;
    desk.play("type 2")?;
    desk.rest()?;
    row(&desk.rows()?, "Nothing left to settle.")?;
    desk.play("key alt-h")?;
    desk.rest()?;
    desk.play("key enter")?;
    desk.rest()?;
    assert!(
        desk.says().starts_with("that version is in the editor"),
        "{}",
        desk.says()
    );
    assert_eq!(desk.text()?, desk.file()?);
    Ok(())
}

/// Dies with answers thrown away by one key, or by none, or by a `y` that a paste or a
/// click came before.
#[test]
fn starting_over_takes_two_presses() -> TestResult {
    let mut desk = clashing()?;
    desk.play("type 10")?;
    desk.rest()?;
    let asks = "y starts over and drops every answer for this file · any other key cancels";
    row(&desk.rows()?, asks)?;
    for other in ["key down", "paste é", "mouse down 100 20\nmouse up 100 20"] {
        desk.play(other)?;
        desk.play("type y0")?;
        desk.rest()?;
        assert!(
            row(&desk.rows()?, "1 left before you can save").is_ok(),
            "after {other}"
        );
    }
    desk.play("type 000")?;
    desk.rest()?;
    let held = desk.rows()?;
    assert!(
        row(&held, "1 left before you can save").is_ok(),
        "it was held"
    );
    desk.play("type y")?;
    desk.rest()?;
    row(&desk.rows()?, "2 left before you can save")?;
    Ok(())
}

/// Dies with answers thrown away by a `y` that came in with the `0`, or in a pane too short to ask
/// or made so since.
#[test]
fn starting_over_is_asked_on_screen_before_a_y_counts() -> TestResult {
    let mut desk = clashing()?;
    desk.play("type 1")?;
    desk.rest()?;
    desk.play("type 0y")?;
    let unseen = "the question was not on screen yet, so nothing was done";
    assert_eq!(desk.says(), unseen);
    row(&review(&mut desk)?, "1 left before you can save")?;
    let mut asked = Vec::new();
    let sizes = (7..=12).flat_map(|high| [(40, high), (120, high)]);
    for (size, shrunk) in sizes.flat_map(|size| [(size, false), (size, true)]) {
        desk.play("type 0")?;
        if shrunk {
            row(&drawn(&mut desk, (120, 30))?, "any other key cancels")?;
        }
        let rows = drawn(&mut desk, size)?;
        let asks = rows.iter().any(|row| row.ends_with("key cancels"));
        let short = rows.iter().any(|row| row.starts_with("too short to ask"));
        assert_ne!(asks, short, "{size:?}: {rows:#?}");
        desk.play("type y")?;
        desk.rest()?;
        let left = if asks { "2 left" } else { "1 left" };
        row(&review(&mut desk)?, left)?;
        if asks {
            desk.play("type 1")?;
            desk.rest()?;
        }
        asked.push(asks);
    }
    assert!(asked.contains(&true) && asked.contains(&false), "{asked:?}");
    Ok(())
}

/// Dies with an older server leaving the person in front of a screen that never comes, or without
/// the two answers that still work.
#[test]
fn an_older_server_says_so_and_a_whole_text_can_still_be_kept() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.unsettled = true;
    desk.play("type mine:")?;
    desk.rest()?;
    desk.rewrite("theirs\n")?;
    desk.pause()?;
    desk.play("key enter")?;
    desk.rest()?;
    assert!(
        desk.says().contains("older and cannot settle"),
        "{}",
        desk.says()
    );
    assert_eq!(desk.bar()?, SAFE);
    desk.pause()?;
    desk.play("type k")?;
    desk.rest()?;
    desk.play("cmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, format!("mine:{TEXT}"));
    Ok(())
}

/// Dies with a clash sent to Yi without the three texts, over words the person had not sent, or
/// with Yi asked before the person said send.
#[test]
fn asking_yi_puts_the_three_texts_in_the_chat_and_sends_nothing() -> TestResult {
    let mut desk = clashing()?;
    desk.play("type a")?;
    assert!(desk.says().starts_with("open the chat"), "{}", desk.says());
    let editor = desk.app.state.focused_pane_id().ok_or("no pane")?;
    desk.play("key alt-v")?;
    for pick in ["key enter", "key down\nkey enter"] {
        desk.app.state.zone = yi_console::model::Zone::Sidebar;
        desk.play(pick)?;
        desk.rest()?;
    }
    let chat = |desk: &mut Desk| {
        let mut said = String::new();
        for id in ["s-1", "s-2"] {
            let session = yi_console::model::SessionId(id.to_owned());
            for chat in desk.app.state.chats_mut(&session) {
                said.push_str(&chat.app.composer_text());
            }
        }
        said
    };
    focus(&mut desk, editor)?;
    desk.play("type a")?;
    let asked = chat(&mut desk);
    for text in [
        "/*é*/const LIMIT: u32 = 20;",
        "const LIMIT: u32 = 25;",
        FILE,
    ] {
        assert!(asked.contains(text), "{text}: {asked}");
    }
    assert!(
        desk.says().contains("send them to ask Yi"),
        "{}",
        desk.says()
    );
    desk.play("type na")?;
    assert_eq!(chat(&mut desk), asked, "words waiting stay");
    assert!(desk.says().contains("words waiting"), "{}", desk.says());
    Ok(())
}

/// Dies with a file the other side deleted asked about by line, or its two answers not taken.
#[test]
fn a_file_deleted_under_the_typing_is_settled_whole() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type mine:")?;
    desk.rest()?;
    std::fs::remove_file(desk.root().join(FILE))?;
    desk.stir()?;
    desk.pause()?;
    desk.play("key enter")?;
    desk.rest()?;
    let rows = desk.rows()?;
    row(&rows, "the file is deleted here")?;
    row(&rows, "mine:fn limit() {")?;
    for key in ["3", "4", "e", "a"] {
        desk.play("type n")?;
        desk.app.state.banner = None;
        desk.play(&format!("type {key}"))?;
        let said = desk.says();
        assert!(said.contains("not settled by line"), "{key}: {said}");
    }
    desk.play("type 1")?;
    desk.rest()?;
    desk.play("cmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, format!("mine:{TEXT}"));
    Ok(())
}

/// Another app answers the first clash.
fn pick_elsewhere(desk: &Desk, side: yi_types::settle::Side) -> TestResult {
    let id = {
        let ask = yi_types::settle::SettleAsk::Start { again: false };
        let (now, _) = yi_runtime::draft::settle(&desk.dir.join("home"), &desk.root(), FILE, ask)?;
        let clash = now.pieces.iter().find(|piece| piece.is_clash());
        yi_types::settle::id_of(&now.pieces, clash.ok_or("no clash")?).ok_or("no id")?
    };
    let pick = yi_types::settle::SettleAsk::Pick {
        id,
        side,
        text: None,
        saw: None,
    };
    yi_runtime::draft::settle(&desk.dir.join("home"), &desk.root(), FILE, pick)?;
    Ok(())
}

/// Dies with a clash answered in one app still asked about in the other, or the second app's
/// answer over the first's.
#[test]
fn a_second_app_sees_what_the_first_settled() -> TestResult {
    let mut desk = clashing()?;
    pick_elsewhere(&desk, yi_types::settle::Side::Theirs)?;
    desk.stir()?;
    let rows = desk.rows()?;
    assert!(rows[0].ends_with("1 settled"), "{}", rows[0]);
    row(&rows, "✓ line 3   the file's kept  const LIMIT: u32 = 25;")?;
    // The other app types into that answer, and a key is pressed here before word of it comes.
    let (home, root) = (desk.dir.join("home"), desk.root());
    let open = yi_types::draft::DraftAsk::Open;
    let held = yi_runtime::draft::answer(&home, &root, FILE, open)?;
    let text = held.text.ok_or("no text")?;
    let own = text.replace("LIMIT: u32 = 25", "PRECIOUS: u32 = 25");
    let splice = yi_types::draft::Splice::between(&text, &own);
    let ask = yi_types::draft::DraftAsk::Edit {
        at: splice.at,
        cut: splice.cut,
        put: splice.put,
        over: held.hash,
        hash: yi_types::draft::hash(own.as_bytes()),
        was: None,
        base: None,
    };
    yi_runtime::draft::answer(&home, &root, FILE, ask)?;
    desk.play("type N3")?;
    desk.rest()?;
    assert!(desk.says().contains("changed since"), "{}", desk.says());
    let kept = "✓ line 3   your own words  const PRECIOUS: u32 = 25;";
    row(&desk.rows()?, kept)?;
    desk.play("type 3")?;
    desk.rest()?;
    row(&desk.rows()?, "✓ lines 3–4  both kept, yours first")?;
    Ok(())
}

/// A console over a session's own copy of a project, main and the session both past their base.
/// Each of `files` clashes.
fn parted(files: &[String]) -> Result<Option<Desk>, Box<dyn Error>> {
    let dir = Scratch::new("yi-desk-bring")?;
    dir.home()?;
    let (main, lane) = (dir.join("main"), dir.join("repo"));
    std::fs::create_dir_all(&main)?;
    let write = |at: &Path, text: &str| -> TestResult {
        for file in files {
            std::fs::write(at.join(file), text)?;
        }
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        git_in(at, &["add", "."])?;
        git_in(at, &[&who[..], &["commit", "-qm", "Work"]].concat())?;
        Ok(())
    };
    git_in(&main, &["init", "-q", "-b", "main"])?;
    write(&main, TEXT)?;
    let lane = lane.to_str().ok_or("a path that is not text")?;
    git_in(&main, &["worktree", "add", "-q", "-b", "yi/0f3e", lane])?;
    write(Path::new(lane), &TEXT.replace("limit", "mine"))?;
    write(&main, &TEXT.replace("limit", "theirs"))?;
    let mut desk = Desk::join(Rc::new(dir), "one.sock")?;
    desk.app.state.zone = yi_console::model::Zone::Sidebar;
    desk.play("key down\nkey enter")?;
    desk.rest()?;
    desk.play("cmd-shift-r")?;
    desk.rest()?;
    if let Some(why) = too_old(&main)? {
        old_git_said(&mut desk, &why)?;
        desk.play("type b")?;
        desk.rest()?;
        old_git_said(&mut desk, &why)?;
        let text = std::fs::read_to_string(desk.root().join(&files[0]))?;
        assert_eq!(text, TEXT.replace("limit", "mine"));
        return Ok(None);
    }
    Ok(Some(desk))
}

/// The review says `why` main cannot come in and what to do, and does not offer it.
fn old_git_said(desk: &mut Desk, why: &str) -> TestResult {
    let one = |text: &str| text.split_whitespace().collect::<String>();
    let rows = review(desk)?;
    let all = one(&rows.concat());
    assert!(
        all.contains(&one(&format!("{why} b looks again."))),
        "{rows:#?}"
    );
    for offer in ["bringitinto", "bringmainin"] {
        assert!(!all.contains(offer), "{offer}: {rows:#?}");
    }
    Ok(())
}

/// Dies with main offered where git is too old to bring it in, with that said only after a press,
/// or with no way to look again once git is updated.
#[test]
fn an_old_git_is_said_before_anybody_presses() -> TestResult {
    let Some(mut desk) = parted(&[FILE.to_owned()])? else {
        return Ok(());
    };
    desk.held = true;
    desk.play("cmd-shift-r\ncmd-shift-r")?;
    desk.rest()?;
    let looks = |ask: &Value| ask["params"]["do"] == "look";
    let at = desk.asks.iter().position(looks).ok_or("no look")?;
    let look = desk.asks.remove(at).ok_or("no look")?;
    let why = "Update git there, or ask the agent to merge main into this chat.";
    let stands = json!({"from": "main", "into": "yi/0f3e", "refused": why, "oldGit": true});
    desk.reply(&look, json!({"result": stands}));
    desk.rest()?;
    old_git_said(&mut desk, why)?;
    desk.asks.clear();
    desk.play("type b")?;
    desk.rest()?;
    assert!(desk.asks.iter().any(looks), "{:?}", desk.asks);
    assert!(!desk.asks.iter().any(|ask| ask["params"]["do"] == "start"));
    Ok(())
}

fn focus(desk: &mut Desk, pane: yi_console::layout::PaneId) -> TestResult {
    let tabs = &desk.app.state.tabs;
    let at = tabs
        .iter()
        .position(|tab| tab.layout.pane_ids().contains(&pane));
    desk.app.state.select_tab(at.ok_or("the pane is gone")?);
    let tab = desk.app.state.tab_mut().ok_or("no tab")?;
    tab.layout.focus_pane(pane);
    desk.app.state.focus_panes();
    Ok(())
}

/// The rows of the review, which has the focus.
fn review(desk: &mut Desk) -> Result<Vec<String>, Box<dyn Error>> {
    drawn(desk, (220, 44))
}

/// The focused pane's rows on a screen of this size.
fn drawn(desk: &mut Desk, size: (u16, u16)) -> Result<Vec<String>, Box<dyn Error>> {
    let theme = desk.app.theme;
    let mut area = yi_console::render::Hits::default().area;
    (area.width, area.height) = size;
    let view = yi_console::render::compute_view(&mut desk.app, area, &theme);
    let pane = view.panes.into_iter().find(|pane| pane.focused);
    let lines = pane.ok_or("no focused pane")?.lines;
    let text = lines
        .iter()
        .map(|line| line.to_string().trim_end().to_owned());
    Ok(text.collect())
}

/// Dies with main brought in without being asked, a clash with no way to it from the review, the
/// session's copy written before the end, or one press throwing the answers away.
#[test]
fn main_is_brought_in_from_the_review_file_by_file() -> TestResult {
    let Some(mut desk) = parted(&[FILE.to_owned()])? else {
        return Ok(());
    };
    row(
        &review(&mut desk)?,
        "main has moved on · b bring it into this chat",
    )?;
    let stands = |desk: &Desk| {
        yi_runtime::draft::bring(&desk.dir.join("home"), &desk.root(), BringAsk::Look)
    };
    assert!(!stands(&desk)?.active, "looking starts nothing");
    desk.play("type b")?;
    desk.rest()?;
    let rows = review(&mut desk)?;
    row(&rows, "main clashes in 1 file · b settle the next · B stop")?;
    row(&rows, "  ● limit.rs · 1 to settle")?;
    // A press of another program's shortcut is not an answer, and any key, paste or click forgets the `B`.
    let before = desk.says();
    let who = "open a file to ask who wrote a line";
    for (held, said) in [("ctrl-s", &*before), ("ctrl-l", &before), ("alt-l", who)] {
        desk.play(&format!("key {held}"))?;
        desk.rest()?;
        assert_eq!(
            (desk.says(), review(&mut desk)?),
            (said.to_owned(), rows.clone()),
            "{held}"
        );
    }
    desk.play("type B")?;
    desk.rest()?;
    row(&review(&mut desk)?, "Stop settling? Answers are dropped")?;
    desk.play("key down\ntype yBB")?;
    desk.rest()?;
    assert!(stands(&desk)?.active, "one press stops nothing");
    row(&review(&mut desk)?, "y stops · any other key cancels")?;
    let review_pane = desk.app.state.focused_pane_id().ok_or("no pane")?;
    for other in ["paste é", "mouse down 100 20\nmouse up 100 20"] {
        desk.play(other)?;
        focus(&mut desk, review_pane)?;
        desk.play("type yB")?;
        desk.rest()?;
        assert!(stands(&desk)?.active, "{other} left the B standing");
    }
    desk.play("type b")?;
    desk.rest()?;
    let rows = desk.rows()?;
    row(&rows, " 2  main's ")?;
    row(&rows, "1 left before main can come in")?;
    desk.play("key alt-h")?;
    desk.rest()?;
    desk.play("key enter")?;
    desk.rest()?;
    let why = "main is being brought into this file. Finish that or abandon it, then go back to a version.";
    assert_eq!(desk.says(), why);
    focus(&mut desk, review_pane)?;
    desk.play("type b")?;
    desk.rest()?;
    row(&desk.rows()?, " 2  main's ")?;
    desk.play("type 2")?;
    desk.rest()?;
    row(
        &desk.rows()?,
        "Nothing left to settle here. Bring main in from the review.",
    )?;
    assert_eq!(desk.file()?, TEXT.replace("limit", "mine"), "not yet");
    focus(&mut desk, review_pane)?;
    row(&review(&mut desk)?, "main is settled · b finish · B stop")?;
    desk.play("type b")?;
    desk.rest()?;
    assert!(
        desk.says().starts_with("main is in this chat now"),
        "{}",
        desk.says()
    );
    assert_eq!(desk.file()?, TEXT.replace("limit", "theirs"));
    Ok(())
}

/// Dies with more clashing files than the review lists cut without a word, or with that word at
/// the limit, or with two presses of `B` leaving the merge going.
#[test]
fn the_review_says_when_it_lists_only_some_of_the_files_that_clash() -> TestResult {
    let names = |many: usize| (0..many).map(|n| format!("é{n}.rs")).collect::<Vec<_>>();
    for (many, cut) in [(6, None), (7, Some("  […] 6 of 7 files listed"))] {
        let Some(mut desk) = parted(&names(many))? else {
            return Ok(());
        };
        desk.play("type b")?;
        desk.rest()?;
        let rows = review(&mut desk)?;
        let said = rows.iter().find(|row| row.contains("files listed"));
        assert_eq!(said.is_some(), cut.is_some(), "{rows:#?}");
        assert!(cut.is_none_or(|cut| said.is_some_and(|row| row.starts_with(cut))));
        desk.play("type B")?;
        review(&mut desk)?;
        desk.play("type y")?;
        desk.rest()?;
        let home = desk.dir.join("home");
        let stands = yi_runtime::draft::bring(&home, &desk.root(), BringAsk::Look)?;
        assert!(!stands.active);
    }
    Ok(())
}

/// Dies with the review stuck for good on a merge asked for as the connection dropped.
#[test]
fn a_merge_asked_for_as_the_connection_drops_is_looked_at_again() -> TestResult {
    let Some(mut desk) = parted(&[FILE.to_owned()])? else {
        return Ok(());
    };
    desk.held = true;
    desk.play("type b")?;
    desk.rest()?;
    // The server began the merge; its answer died with the socket.
    yi_runtime::draft::bring(&desk.dir.join("home"), &desk.root(), BringAsk::Start)?;
    assert_eq!(desk.asks.len(), 1);
    desk.asks.clear();
    let reason = "gone".to_owned();
    desk.event(ClientEvent::Disconnected { reason });
    desk.held = false;
    desk.event(ClientEvent::Connected);
    desk.rest()?;
    row(&review(&mut desk)?, "main clashes in 1 file")?;
    desk.play("type b")?;
    desk.rest()?;
    row(&desk.rows()?, "1 left before main can come in")?;
    Ok(())
}

const COMING: &str = "main is coming in · B stop, answers kept";

/// The review of a settled merge whose finish the server has not answered.
fn finishing() -> Result<Option<Desk>, Box<dyn Error>> {
    let Some(mut desk) = parted(&[FILE.to_owned()])? else {
        return Ok(None);
    };
    desk.play("type b")?;
    desk.rest()?;
    let pane = desk.app.state.focused_pane_id().ok_or("no pane")?;
    desk.play("type b")?;
    desk.rest()?;
    desk.play("type 1")?;
    desk.rest()?;
    focus(&mut desk, pane)?;
    desk.held = true;
    desk.play("type b")?;
    desk.rest()?;
    row(&review(&mut desk)?, COMING)?;
    Ok(Some(desk))
}

/// Dies with a finish that takes longer than any other ask given up on, so that `B` asks about
/// answers instead of ending git; or waited for though the worker that was asked is gone.
#[test]
fn a_finish_is_waited_for_until_its_worker_goes() -> TestResult {
    let Some(mut desk) = finishing()? else {
        return Ok(());
    };
    std::thread::sleep(Duration::from_millis(10_200));
    desk.rest()?;
    row(&review(&mut desk)?, COMING)?;
    assert_eq!(desk.asks.len(), 1, "looked at as if it were lost");
    let asked = desk.asks.pop_front().ok_or("no finish")?;
    desk.held = false;
    let update = json!({"sessionUpdate": "_yi/worker_replaced", "binary": "yi", "generation": 2});
    let params = json!({"sessionId": asked["params"]["sessionId"], "update": update});
    desk.event(ClientEvent::Frame(
        json!({"jsonrpc": "2.0", "method": "session/update", "params": params}),
    ));
    desk.rest()?;
    row(&review(&mut desk)?, "main is settled · b finish · B stop")?;
    Ok(())
}

/// Dies with no way out while git writes the session's copy, a stop that takes the answers, or
/// the command that puts back what git left cut off, or gone at the next look.
#[test]
fn a_finish_that_hangs_is_stopped_by_one_press() -> TestResult {
    let Some(mut desk) = finishing()? else {
        return Ok(());
    };
    desk.play("type B")?;
    desk.rest()?;
    let asks: Vec<Value> = desk.asks.drain(..).collect();
    let does: Vec<_> = asks
        .iter()
        .map(|ask| ask["params"]["do"].as_str())
        .collect();
    assert_eq!(does, [Some("finish"), Some("stop")]);
    let back = "git stopped part way. To take out only these: `git -C '/日本' stash push --all`.";
    let home = desk.dir.join("home");
    let mut stands = json!(yi_runtime::draft::bring(
        &home,
        &desk.root(),
        BringAsk::Look
    )?);
    stands["said"] = json!(back);
    for ask in asks.iter().rev() {
        desk.reply(ask, json!({"result": stands}));
        desk.rest()?;
    }
    desk.held = false;
    desk.stir()?;
    desk.rest()?;
    let rows = review(&mut desk)?;
    row(&rows, "main is settled · b finish · B stop")?;
    let one = |text: &str| text.split_whitespace().collect::<String>();
    assert!(one(&rows.concat()).contains(&one(back)), "{rows:#?}");
    Ok(())
}

/// Dies with an undo that takes back what a clash's answer put there, given here or in another
/// app, or that loses a word typed before the clash came or into its answer.
#[test]
fn undo_after_clashes_takes_back_only_typed_words() -> TestResult {
    for here in [true, false] {
        let mut desk = clashing()?;
        if here {
            desk.play("type 2")?;
        } else {
            pick_elsewhere(&desk, yi_types::settle::Side::Theirs)?;
            desk.stir()?;
            desk.play("type n")?;
        }
        desk.rest()?;
        desk.play("type e")?;
        desk.rest()?;
        let answered = desk.text()?;
        assert!(answered.contains("\nconst LIMIT: u32 = 25;"), "{answered}");
        desk.play("type own")?;
        desk.rest()?;
        desk.play("key esc")?;
        desk.rest()?;
        desk.play("cmd-s")?;
        desk.rest()?;
        desk.rest()?;
        let saved = desk.text()?;
        assert_eq!(desk.file()?, saved, "{here}");
        assert!(saved.contains("\nown/*é*/let at = 1;"), "{saved}");
        while desk.says() != "nothing to undo" {
            desk.play("cmd-u")?;
        }
        // The word typed on the line taken from the file went with that answer.
        let left = FAR.replace("time", "io").replace("= 20", "= 25");
        assert_eq!(desk.text()?, left, "{here}");
        desk.play(&"cmd-shift-u\n".repeat(20))?;
        assert_eq!(desk.text()?, saved, "{here}");
    }
    Ok(())
}
