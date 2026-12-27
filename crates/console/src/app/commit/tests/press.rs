//! What a press means here: which take a yes, which are refused in words, and what an answer that
//! went missing or came late leaves on show.

use std::error::Error;

use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::{Value, json};
use yi_types::commit::{COMMIT_MESSAGE_METHOD, COMMIT_METHOD, PUSH_METHOD};

use super::{Desk, large, recorded, said};
use crate::app::commit::Ask;
use crate::client::{ClientEvent, Outbound};
use crate::model::PaneContent;

const CANCELS: &str = " · any other key cancels";

/// Whether the merge on its way was given up since the last call.
fn given_up(desk: &mut Desk) -> bool {
    let (outbound, asked) = Outbound::capture();
    desk.app.send_brings(&outbound);
    asked.try_iter().any(|frame| frame.contains("abandon"))
}

/// Gives the session a title to land under.
fn named(desk: &mut Desk) {
    desk.app.state.upsert_row(crate::model::SessionRow {
        id: desk.session.clone(),
        root: "/r".to_owned(),
        status: crate::model::SessionStatus::Idle,
        attached: true,
        name: Some("Größe 日本".to_owned()),
        created_ms: 0,
        last_ms: 0,
        pinned: None,
    });
}

/// Dies when `l` arms a landing the uncommitted view does not show, so the next key lands unasked.
#[test]
fn a_landing_is_asked_in_sight_over_the_uncommitted_files() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    named(&mut desk);
    let keys = "b bring main in  l land  u put back";
    assert!(desk.shows(keys), "{:#?}", desk.rows());
    let asks = format!("y sends /land Größe 日本{CANCELS}");
    desk.press("l");
    assert!(desk.has(&asks), "{:#?}", desk.rows());
    desk.press("lll");
    assert_eq!(desk.app.state.banner, None, "a held key landed it");
    desk.press("↓y");
    assert!(!desk.has(&asks));
    assert_eq!(desk.app.state.banner, None, "a key between the two");
    desk.press("ly");
    let sent = "no chat holds this session, so nothing was sent to land";
    assert_eq!(desk.app.state.banner.as_deref(), Some(sent));
    Ok(())
}

/// Dies when a look the host refused ticks again what a person had left out.
#[test]
fn a_refused_look_leaves_the_ticks() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.press("↓ ");
    let refused = json!({"result": {"id": "", "refused": "A merge is on its way.", "files": []}});
    desk.answer(Ask::Changes, &refused);
    assert!(desk.has("A merge is on its way."), "{:#?}", desk.rows());
    desk.look("back", |_| ())?;
    assert!(
        desk.has("1 of 2 pieces · 1 file · +1"),
        "{:#?}",
        desk.rows()
    );
    Ok(())
}

/// Dies when the arrow a long piece names opens nothing: a file of one piece has it on its own row,
/// and one of several opens them all.
#[test]
fn the_arrow_opens_what_the_row_holds() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::new();
    let added: String = (1..=20).map(|n| format!("+日本 {n}\n")).collect();
    let mut one = large(2);
    one["result"]["files"][0]["hunks"] = json!(["only"]);
    one["result"]["files"][0]["patch"] =
        json!(format!("--- a/0\n+++ b/0\n@@ -0,0 +1,20 @@\n{added}"));
    desk.answer(Ask::Changes, &one);
    let ends = |desk: &mut Desk, words: &str| {
        let rows = desk.rows_in(60, 400);
        rows.iter().filter(|row| row.ends_with(words)).count()
    };
    let more = " · → opens";
    let cut = ends(&mut desk, more);
    assert_eq!(ends(&mut desk, "日本 20"), 0);
    desk.press("→");
    assert_eq!(ends(&mut desk, "日本 20"), 1);
    assert_eq!(ends(&mut desk, more), cut - 1);
    desk.press("↓→");
    assert_eq!((ends(&mut desk, "日本 40"), ends(&mut desk, more)), (1, 0));
    desk.press("←");
    assert_eq!(ends(&mut desk, "日本 40"), 0);
    Ok(())
}

/// Dies when a draft or a commit whose answer went with the connection is waited for for ever.
#[test]
fn what_a_lost_connection_took_is_said() -> Result<(), Box<dyn Error>> {
    let (outbound, sent) = Outbound::capture();
    let mut desk = Desk::told()?;
    desk.outbound = outbound;
    let lost = "The connection went away before the answer came.";
    for (keys, waits) in [("d", "Yi is drafting…"), ("eMine⎋c", "Committing…")] {
        desk.press(keys);
        desk.app.ask_commits(&desk.outbound);
        assert!(desk.shows(waits), "{:#?}", desk.rows());
        desk.drop_link();
        assert!(!desk.shows(waits), "{:#?}", desk.rows());
        assert!(desk.shows(lost), "{:#?}", desk.rows());
        desk.app
            .reduce_client(&desk.outbound, ClientEvent::Connected);
        assert!(desk.shows(lost), "it is gone before it was read");
        sent.try_iter().count();
    }
    desk.press("c");
    assert_eq!(desk.methods(), [COMMIT_METHOD], "it cannot be tried again");
    Ok(())
}

/// Dies when a key pressed while nothing is connected goes off by itself once it is, or is
/// swallowed without a word.
#[test]
fn a_key_that_needs_the_host_is_refused_without_one() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.press("eMine⎋u");
    desk.drop_link();
    for key in ["y", "c", "p", "u", "d"] {
        desk.app.state.banner = None;
        desk.press(key);
        assert_eq!(desk.methods(), Vec::<&str>::new(), "{key}");
        let said = Some("not connected, so nothing was asked: press it again once Yi is back");
        assert_eq!(desk.app.state.banner.as_deref(), said, "{key}");
        assert!(!desk.shows("Committing…"), "{key}");
    }
    desk.press(" ");
    assert!(desk.shows("0 of 2 pieces"), "a tick needs no host");
    let stands = yi_types::settle::BringResult {
        from: "main".to_owned(),
        active: true,
        ..Default::default()
    };
    desk.app.state.link = crate::model::Link::Connected;
    desk.app.diff_mut(&desk.session).bring.stands = Some(stands);
    desk.press("B");
    desk.drop_link();
    desk.press("yb");
    let up = ClientEvent::Connected;
    desk.app.reduce_client(&desk.outbound, up);
    let (outbound, asked) = Outbound::capture();
    desk.app.send_brings(&outbound);
    assert_eq!(
        asked.try_iter().count(),
        0,
        "a merge was given up by itself"
    );
    Ok(())
}

/// Dies when a push asked for after its commit waits until the review is on show again.
#[test]
fn a_push_follows_its_commit_out_of_sight() -> Result<(), Box<dyn Error>> {
    let (outbound, sent) = Outbound::capture();
    let mut desk = Desk::told()?;
    desk.outbound = outbound;
    desk.look("work", |answer| {
        answer["push"] = json!({"remote": "origin", "branch": "work"});
    })?;
    desk.press("eMine⎋p");
    desk.app.ask_commits(&desk.outbound);
    if let Some(pane) = desk.app.state.focused_pane_mut() {
        pane.content = PaneContent::Editor(Box::new(crate::editor_view::Tabs::new(
            crate::model::Editor::new("/r/ü", "", "/r".to_owned()),
        )));
    }
    desk.answer(Ask::Commit(Some(None)), &recorded("commit")?);
    desk.app.ask_commits(&desk.outbound);
    let pushes = sent.try_iter().filter(|frame| frame.contains(PUSH_METHOD));
    assert_eq!(pushes.count(), 1);
    Ok(())
}

/// Dies when a question that says any other key cancels it outlives a key pressed elsewhere, a
/// paste or a click, or takes the key that asked it, held down, for its answer.
#[test]
fn a_question_is_answered_by_the_next_key_alone() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::on_main()?;
    desk.press("eMine⎋");
    let pushes = format!("The project's work lands there. y pushes{CANCELS}");
    let backs = format!("y puts it back as the last commit has it{CANCELS}");
    for (key, asks, method) in [
        ("u", backs, yi_types::lane::REVERT_HUNK_METHOD),
        ("p", pushes, COMMIT_METHOD),
    ] {
        desk.press(&key.repeat(9));
        assert_eq!(desk.methods(), Vec::<&str>::new(), "{key} was held");
        assert!(said(&desk.rows(), &asks), "{:#?}", desk.rows());
        for other in ["elsewhere", "paste", "click"] {
            desk.press(key);
            match other {
                "elsewhere" => {
                    desk.app.state.zone = crate::model::Zone::Sidebar;
                    desk.press("↓");
                    desk.app.state.zone = crate::model::Zone::Panes;
                }
                "paste" => {
                    let paste = Event::Paste("é".to_owned());
                    desk.app.handle_event(&desk.outbound, paste);
                }
                _ => {
                    let down = Event::Mouse(MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column: 0,
                        row: 0,
                        modifiers: KeyModifiers::NONE,
                    });
                    desk.app.handle_event(&desk.outbound, down);
                }
            }
            assert!(!said(&desk.rows(), &asks), "{key}, then {other}");
            desk.press("y");
            assert_eq!(desk.methods(), Vec::<&str>::new(), "{key}, then {other}");
        }
        desk.press(&format!("{key}y"));
        assert_eq!(desk.methods(), [method]);
    }
    Ok(())
}

/// Dies when `y` does what a pane is too short to ask, or was made too short to go on asking, or a
/// pane one row taller asks nothing or names keys beside the question that would only cancel it.
#[test]
fn a_question_too_tall_for_its_pane_is_not_answered() -> Result<(), Box<dyn Error>> {
    let pushes = format!("The project's work lands there. y pushes{CANCELS}");
    let backs = format!("y puts it back as the last commit has it{CANCELS}");
    let stops = format!("it then says what was written. y stops{CANCELS}");
    let stands = yi_types::settle::BringResult {
        from: "main".to_owned(),
        active: true,
        ..Default::default()
    };
    for (key, asks) in [("u", &backs), ("p", &pushes), ("B", &stops)] {
        let mut fits = Vec::new();
        let sizes = (3..=24).flat_map(|high| [(40, high), (80, high)]);
        let sizes = sizes.flat_map(|size| [(size, false), (size, true)]);
        for ((width, height), shrunk) in sizes {
            let mut desk = Desk::on_main()?;
            desk.app.diff_mut(&desk.session).bring.stands = Some(stands.clone());
            desk.press("eMine⎋");
            desk.ahead(key);
            if shrunk {
                assert!(said(&desk.rows(), asks), "{key}: {:#?}", desk.rows());
            }
            let rows = desk.rows_in(width, height);
            let asked = said(&rows, asks);
            desk.ahead("y");
            let done = given_up(&mut desk) || !desk.methods().is_empty();
            let at = format!("{key} at {width}x{height}, shrunk {shrunk}");
            assert_eq!(done, asked, "{at}: {rows:#?}");
            let short = "too short to ask here: make it taller";
            let told = rows.iter().any(|row| row == short);
            assert_ne!(asked, told, "{key} at {width}x{height}: {rows:#?}");
            let keys = said(&rows, "space pick");
            assert!(!asked || !keys, "{key} at {width}x{height}: {rows:#?}");
            if asked {
                fits.push((width, height));
            }
        }
        for size in [(80, 14), (40, 20)] {
            assert!(fits.contains(&size), "{key} at {size:?}");
        }
        assert!(!fits.contains(&(40, 3)), "{key}: every height was enough");
    }
    Ok(())
}

/// Dies when words typed into a review all at once push, put back, land or give up a merge.
#[test]
fn an_answer_typed_ahead_of_its_question_does_nothing() -> Result<(), Box<dyn Error>> {
    for keys in ["py", "uy", "only", "By"] {
        let mut desk = Desk::on_main()?;
        named(&mut desk);
        desk.app.diff_mut(&desk.session).bring.stands = Some(yi_types::settle::BringResult {
            from: "main".to_owned(),
            active: true,
            ..Default::default()
        });
        desk.press("eMine⎋");
        desk.ahead(keys);
        assert_eq!(desk.methods(), Vec::<&str>::new(), "{keys}");
        assert!(!given_up(&mut desk), "{keys}");
        let unseen = "the question was not on screen yet, so nothing was done";
        assert_eq!(desk.app.state.banner.as_deref(), Some(unseen), "{keys}");
        assert!(desk.shows(CANCELS), "{keys}: {:#?}", desk.rows());
        desk.ahead("y");
        assert!(!desk.shows(CANCELS), "{keys}: {:#?}", desk.rows());
        assert_ne!(desk.app.state.banner.as_deref(), None);
    }
    Ok(())
}

/// Dies when the push a made commit still waits on is given up, or made, by a key pressed while its
/// question is not on screen.
#[test]
fn a_push_still_owed_is_asked_once_its_review_is_on_show() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.look("ahead", |answer| {
        answer["push"] = json!({"remote": "origin", "branch": "work", "ahead": 1});
    })?;
    let confirm = json!({"result": {"confirm": "work", "output": ""}});
    desk.press("s");
    desk.answer(Ask::Push, &confirm);
    desk.press("↓sss");
    assert!(desk.shows("p pushes"), "{:#?}", desk.rows());
    desk.rows_in(40, 3);
    desk.ahead("↓p");
    assert_eq!(desk.methods(), Vec::<&str>::new());
    desk.press("p");
    assert_eq!(desk.methods(), [PUSH_METHOD]);
    Ok(())
}

/// Dies when a yes to one branch pushes another, the folder having moved while the question stood.
#[test]
fn a_question_goes_with_the_branch_it_named() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::on_main()?;
    desk.press("eMine⎋p");
    let refused = json!({"result": {"id": "", "refused": "A merge is on its way.", "files": []}});
    desk.answer(Ask::Changes, &refused);
    assert!(!desk.shows("somewhere else"), "{:#?}", desk.rows());
    desk.look("main again", |answer| {
        answer["push"] = json!({"remote": "origin", "branch": "main", "main": true});
    })?;
    assert!(desk.shows("y pushes"), "{:#?}", desk.rows());
    desk.look("moved", |answer| {
        answer["push"] = json!({"remote": "origin", "branch": "wörk"});
    })?;
    assert!(!desk.shows("y pushes"), "{:#?}", desk.rows());
    let moved = "A push goes somewhere else now, so nothing was pushed.";
    assert!(desk.shows(moved), "{:#?}", desk.rows());
    desk.press("y");
    assert_eq!(desk.methods(), Vec::<&str>::new());
    Ok(())
}

/// Dies when `d` drops a message the person wrote for one of Yi's.
#[test]
fn a_draft_is_written_over_no_words_but_its_own() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let draft = json!({"result": {"text": "Add 日本"}});
    desk.press("d");
    desk.answer(Ask::Draft, &draft);
    assert!(desk.shows("d draft again"), "{:#?}", desk.rows());
    desk.press("d");
    assert_eq!(desk.methods(), [COMMIT_MESSAGE_METHOD; 2]);
    desk.answer(Ask::Draft, &draft);
    desk.press("e!⎋");
    assert!(!desk.shows("d draft"), "{:#?}", desk.rows());
    desk.press("d");
    assert_eq!(desk.methods(), Vec::<&str>::new());
    assert!(desk.shows("Add 日本!"));
    let said = "The message is yours: clear it, and d has Yi draft one.";
    assert!(desk.has(said), "{:#?}", desk.rows());
    Ok(())
}

/// Dies when a draft that comes after the commit talks over how the commit went.
#[test]
fn a_late_draft_says_nothing_over_a_commit() -> Result<(), Box<dyn Error>> {
    for first in [true, false] {
        let mut desk = Desk::told()?;
        desk.press("deMine⎋c");
        assert_eq!(desk.methods(), [COMMIT_MESSAGE_METHOD, COMMIT_METHOD]);
        let draft = json!({"result": {"text": "Another"}});
        if first {
            desk.answer(Ask::Draft, &draft);
        }
        desk.answer(Ask::Commit(None), &recorded("commit")?);
        if !first {
            desk.answer(Ask::Draft, &draft);
        }
        assert!(desk.shows("Committed "), "{:#?}", desk.rows());
        assert!(!desk.shows("You typed"), "{:#?}", desk.rows());
        assert!(!desk.shows("Another"), "{:#?}", desk.rows());
    }
    Ok(())
}

/// Dies when an earlier draft's late answer is taken for the one asked for since a commit.
#[test]
fn a_late_draft_is_not_the_next_ones() -> Result<(), Box<dyn Error>> {
    let (outbound, sent) = Outbound::capture();
    let mut desk = Desk::told()?;
    desk.outbound = outbound;
    desk.press("d");
    desk.app.ask_commits(&desk.outbound);
    desk.press("eMine⎋c");
    desk.answer(Ask::Commit(None), &recorded("commit")?);
    desk.press("d");
    desk.app.ask_commits(&desk.outbound);
    let asked = sent.try_iter().filter_map(|frame| {
        let frame: Value = serde_json::from_str(&frame).ok()?;
        (frame["method"] == COMMIT_MESSAGE_METHOD).then(|| frame["id"].clone())
    });
    let asked: Vec<Value> = asked.collect();
    assert_eq!(asked.len(), 2);
    for (id, text) in asked.iter().zip(["Größe", "日本"]) {
        assert!(desk.shows("Yi is drafting…"), "{:#?}", desk.rows());
        let answer = json!({"jsonrpc": "2.0", "id": id, "result": {"text": text}});
        let answer = ClientEvent::Frame(answer);
        desk.app.reduce_client(&desk.outbound, answer);
        assert!(!desk.shows("Größe"), "{:#?}", desk.rows());
    }
    assert!(desk.shows("日本"), "{:#?}", desk.rows());
    Ok(())
}

/// Dies when words are typed or pasted where nobody can see them.
#[test]
fn the_message_is_drawn_while_it_is_typed() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.app.paste("日本".to_owned());
    let said = Some("press e first: a paste goes into the message");
    assert_eq!(desk.app.state.banner.as_deref(), said);
    desk.press("e");
    desk.look("clean", |answer| {
        (answer["files"], answer["push"]) = (json!([]), Value::Null);
    })?;
    desk.press("Größe");
    assert!(desk.shows("Größe"), "{:#?}", desk.rows());
    desk.look("back", |_| ())?;
    let short = desk.rows_in(100, 11);
    assert!(short.iter().any(|row| row.contains("Größe")), "{short:#?}");
    Ok(())
}

/// Dies when a short pane drops rows under the files, or a hook's first lines go, without a word on
/// how many and where the rest is.
#[test]
fn a_short_pane_and_a_long_hook_say_what_is_not_shown() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let printed: String = (1..=9).map(|n| format!("rot 日本 {n}\n")).collect();
    let refused = json!({"result": {"refused": "The hook refused it.", "output": printed}});
    desk.answer(Ask::Commit(None), &refused);
    let cut = "  […] the last 6 of 9 lines · 6 at most · commit in a terminal to read them all";
    assert!(desk.has(cut), "{:#?}", desk.rows());
    let whole = desk.rows_in(100, 60);
    let first = whole.iter().position(|row| row.starts_with("╭ message "));
    let first = first.ok_or("no message box")?;
    let foot: Vec<&String> = whole.iter().skip(first).collect();
    let short = desk.rows_in(100, 20);
    let said = short.iter().position(|row| row.contains("[…] the last "));
    let said = said.ok_or(format!("{short:#?}"))?;
    let kept: Vec<&String> = short.iter().skip(said + 1).collect();
    assert_eq!(kept, foot[foot.len() - kept.len()..], "{short:#?}");
    let words = format!(
        "  […] the last {} of {} rows · half the pane · make it taller to see the rest",
        kept.len(),
        foot.len()
    );
    assert_eq!(short[said], words);
    Ok(())
}

/// Dies when `a` ticks a file Yi is still writing, or a sum of nothing ends in a bare dot.
#[test]
fn all_leaves_out_what_yi_is_writing() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.look("writing", |answer| {
        let mut other = answer["files"][0].clone();
        (other["path"], other["editing"]) = (json!("日本/b.rs"), json!(true));
        if let Some(files) = answer["files"].as_array_mut() {
            files.push(other);
        }
    })?;
    assert!(desk.shows("2 of 4 pieces"), "{:#?}", desk.rows());
    desk.press("a");
    assert!(desk.has("0 of 4 pieces · 0 files"), "{:#?}", desk.rows());
    desk.press("a");
    assert!(desk.shows("2 of 4 pieces"), "{:#?}", desk.rows());
    Ok(())
}
