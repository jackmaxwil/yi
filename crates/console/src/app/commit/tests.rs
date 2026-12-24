//! A review's uncommitted view over the recorded `_yi/changes` exchange: what each key sends, and
//! what the pane says while it waits and after.

use std::error::Error;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use serde_json::{Value, json};
use yi_types::commit::{
    COMMIT_CHANGED, COMMIT_MESSAGE_METHOD, COMMIT_METHOD, COMMIT_STOP_METHOD, PUSH_METHOD,
};

use super::Ask;
use crate::app::App;
use crate::client::{ClientEvent, Outbound};
use crate::model::{PaneContent, ReviewScope, SessionId};

const RECORDED: &str = include_str!("../../../../types/tests/fixtures/acp/methods/commit-v1.jsonl");
const TOLD: &str = include_str!("../../../../types/tests/fixtures/acp/commit-changed-v1.jsonl");

struct Desk {
    app: App,
    outbound: Outbound,
    session: SessionId,
}

fn recorded(id: &str) -> Result<Value, Box<dyn Error>> {
    let frames = RECORDED.lines().map(serde_json::from_str::<Value>);
    let answer = frames.filter_map(Result::ok).find(|frame| {
        frame["id"] == id && (frame.get("result").is_some() || frame.get("error").is_some())
    });
    Ok(answer.ok_or_else(|| format!("no answer {id}"))?)
}

impl Desk {
    /// A review of one session, open on its default scope with nothing told yet.
    fn new() -> Self {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.state.zone = crate::model::Zone::Panes;
        let (outbound, _) = Outbound::capture();
        let session = SessionId("s-a".to_owned());
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::SessionDiff {
                session: session.clone(),
                scope: ReviewScope::default(),
                drawn: None,
                ui: crate::panes::ReviewUi::default(),
            };
        }
        Self {
            app,
            outbound,
            session,
        }
    }

    /// The same review once the host has answered with the recorded two pieces.
    fn told() -> Result<Self, Box<dyn Error>> {
        let mut desk = Self::new();
        desk.answer(Ask::Changes, &recorded("changes")?);
        Ok(desk)
    }

    fn answer(&mut self, ask: Ask, reply: &Value) {
        self.app.commit_answered(&self.session.clone(), &ask, reply);
    }

    fn press(&mut self, keys: &str) {
        for key in keys.chars() {
            let code = match key {
                '↓' => KeyCode::Down,
                '→' => KeyCode::Right,
                '⎋' => KeyCode::Esc,
                '⏎' => KeyCode::Enter,
                key => KeyCode::Char(key),
            };
            let key = KeyEvent::new(code, KeyModifiers::NONE);
            self.app.handle_event(&self.outbound, Event::Key(key));
        }
    }

    /// What the keys since the last call asked the host for, its looks at the folder aside.
    fn sent(&mut self) -> Vec<(&'static str, Value)> {
        let commit = &mut self
            .app
            .state
            .diffs
            .entry(self.session.clone())
            .or_default()
            .commit;
        let asks = std::mem::take(&mut commit.asks).into_iter();
        let pressed = asks.filter(|(ask, ..)| *ask != Ask::Changes);
        pressed
            .map(|(_, method, params)| (method, params))
            .collect()
    }

    fn rows(&mut self) -> Vec<String> {
        self.rows_at(100)
    }

    fn rows_at(&mut self, width: u16) -> Vec<String> {
        let theme = self.app.theme;
        let area = Rect::new(0, 0, width, 44);
        let view = crate::render::compute_view(&mut self.app, area, &theme);
        let pane = view
            .panes
            .iter()
            .find(|pane| pane.title.starts_with("Review"));
        let lines = pane.map_or(&[][..], |pane| &pane.lines);
        let text = |line: &ratatui::text::Line<'_>| -> String {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        };
        lines
            .iter()
            .map(|line| text(line).trim_end().to_owned())
            .collect()
    }

    fn has(&mut self, row: &str) -> bool {
        self.rows().iter().any(|shown| shown == row)
    }
}

/// Dies when a commit takes a piece left out of it or an earlier one, or the message without its
/// last word, or a second press of `c` is let in while the first still runs.
#[test]
fn a_commit_is_sent_with_the_ticked_piece_and_the_typed_message() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let rows = desk.rows();
    assert!(
        rows.first()
            .is_some_and(|row| row.starts_with(" uncommitted 1 ")),
        "{rows:#?}"
    );
    desk.press("↓ ");
    let rows = desk.rows();
    let file = "[-] src/limit 日本.rs  1 of 2 pieces";
    assert!(
        rows.iter()
            .any(|row| row.starts_with(file) && row.ends_with("+2 −1")),
        "{rows:#?}"
    );
    assert!(desk.has("  [ ] piece 1 · line 3"), "{rows:#?}");
    assert!(desk.has("1 of 2 pieces · 1 file · +1"), "{rows:#?}");
    let narrow = desk.rows_at(60);
    let last = narrow.iter().rev().find(|row| !row.is_empty());
    let last = last.ok_or("an empty pane")?;
    assert!(
        last.ends_with("u put back"),
        "a key fell off a narrow pane: {narrow:#?}"
    );
    desk.press("c");
    assert_eq!(desk.sent(), []);
    assert!(desk.has("The commit needs a message: e writes it, d has Yi draft it."));
    desk.press("eAdd c⏎⏎It is 日本.⎋cc");
    let recorded: Value = serde_json::from_str(
        (RECORDED.lines())
            .find(|line| line.contains(r#""id":"commit","method""#))
            .ok_or("no commit")?,
    )?;
    let sent = desk.sent();
    let [(method, params)] = &sent[..] else {
        return Err(format!("{sent:?}").into());
    };
    assert_eq!(*method, COMMIT_METHOD);
    assert_eq!(params["pieces"], recorded["params"]["pieces"]);
    assert_eq!(params["message"], "Add c\n\nIt is 日本.");
    desk.answer(Ask::Commit(None), &self::recorded("commit")?);
    let rows = desk.rows();
    assert!(
        rows.iter().any(|row| row.starts_with("Committed ")),
        "{rows:#?}"
    );
    let left_out = desk.has("1 of 2 pieces · 1 file · +1");
    assert!(left_out, "the commit ticked the piece left out of it");
    desk.answer(
        Ask::Changes,
        &json!({"result": {"id": "clean", "files": []}}),
    );
    desk.answer(Ask::Changes, &self::recorded("changes")?);
    let fresh = desk.has("2 of 2 pieces · 1 file · +2 −1");
    assert!(fresh, "the ticks outlived the work they were for");
    Ok(())
}

/// Dies when a running hook's words or its Stop are missing from an app that did not start it, or
/// a refused commit loses the message the person wrote.
#[test]
fn a_running_hook_is_shown_with_its_stop_and_a_refusal_keeps_the_message()
-> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.press("eMine⎋");
    for line in TOLD.lines() {
        let mut update: Value = serde_json::from_str(line)?;
        assert_eq!(update["sessionUpdate"], COMMIT_CHANGED);
        let frame = |update: &Value| {
            ClientEvent::Frame(json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s-a", "update": update}}))
        };
        update["output"] = json!("checking 日本\nred\u{1b}[31m\n");
        desk.app.reduce_client(&desk.outbound, frame(&update));
        let running = update["running"] == true;
        assert_eq!(desk.has("Committing…  x stop"), running, "{update}");
        assert_eq!(desk.has("  checking 日本"), running, "{update}");
        desk.press("cx");
        let stops = vec![(COMMIT_STOP_METHOD, json!({}))];
        assert!(!running || desk.sent() == stops);
        desk.sent();
    }
    desk.answer(Ask::Commit(None), &recorded("stopped")?);
    assert!(desk.has("Stopped. Nothing was committed."));
    assert!(
        desk.rows().iter().any(|row| row.contains("│Mine")),
        "{:#?}",
        desk.rows()
    );
    Ok(())
}

/// Dies when one press sends the main branch away, or puts back a piece the cursor has left or that
/// changed under it.
#[test]
fn the_main_branch_and_a_put_back_each_take_a_second_press() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let mut answer = recorded("changes")?;
    answer["result"]["id"] = json!("with main");
    answer["result"]["push"] =
        json!({"remote": "origin", "branch": "main", "main": true, "ahead": 0});
    desk.answer(Ask::Changes, &answer);
    desk.press("eAll⎋p");
    assert_eq!(desk.sent(), []);
    assert!(desk.has("p again to push to origin/main, the main branch · any other key cancels"));
    desk.press("↓p");
    assert_eq!(desk.sent(), [], "a press between the two still counted");
    desk.press("p");
    let sent = desk.sent();
    assert_eq!(
        sent.first().map(|(method, _)| *method),
        Some(COMMIT_METHOD),
        "{sent:?}"
    );
    let committed = Ask::Commit(Some(Some("main".to_owned())));
    desk.answer(committed, &recorded("commit")?);
    assert_eq!(desk.sent(), [(PUSH_METHOD, json!({"confirm": "main"}))]);
    let mut desk = Desk::told()?;
    desk.press("↓u↓u");
    assert_eq!(desk.sent(), []);
    desk.press("u");
    let hunk = &recorded("changes")?["result"]["files"][0]["hunks"][1];
    let back = json!({"path": "src/limit 日本.rs", "id": hunk});
    assert_eq!(desk.sent(), [(yi_types::lane::REVERT_HUNK_METHOD, back)]);
    desk.press("u");
    let mut answer = recorded("changes")?;
    answer["result"]["id"] = json!("moved");
    answer["result"]["files"][0]["hunks"][1] = json!("another piece");
    desk.answer(Ask::Changes, &answer);
    desk.press("u");
    assert_eq!(desk.sent(), [], "the piece moved between the two presses");
    Ok(())
}

/// Dies when work left out of a commit keeps that commit from being pushed, or a yes to the main
/// branch commits what is left in place of pushing what was made.
#[test]
fn a_made_commit_is_pushed_past_what_was_left_out() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let mut answer = recorded("changes")?;
    answer["result"]["id"] = json!("ahead");
    answer["result"]["push"] = json!({"remote": "origin", "branch": "work", "ahead": 1});
    desk.answer(Ask::Changes, &answer);
    desk.press("p");
    assert_eq!(desk.sent(), [], "a ticked piece was left behind");
    desk.answer(
        Ask::Push,
        &json!({"result": {"confirm": "work", "output": ""}}),
    );
    assert!(desk.has("p again to push to origin/work, the main branch · any other key cancels"));
    desk.press("p");
    assert_eq!(desk.sent(), [(PUSH_METHOD, json!({"confirm": "work"}))]);
    desk.answer(
        Ask::Push,
        &json!({"result": {"pushed": "origin/work", "output": ""}}),
    );
    desk.press(" p");
    assert_eq!(desk.sent(), [(PUSH_METHOD, json!({ "confirm": null }))]);
    Ok(())
}

/// Dies when a scope a person chose is taken from them by an answer that came later, or an older
/// Yi leaves the review without a word on why nothing can be picked.
#[test]
fn a_chosen_scope_stays_and_an_older_host_is_said_in_words() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::new();
    desk.press("s");
    desk.answer(Ask::Changes, &recorded("changes")?);
    let rows = desk.rows();
    assert_eq!(
        rows.get(1).map(String::as_str),
        Some("the last turn's edits"),
        "{rows:#?}"
    );
    desk.press("ss");
    assert!(
        desk.has("2 of 2 pieces · 1 file · +2 −1"),
        "{:#?}",
        desk.rows()
    );
    let mut old = Desk::new();
    let refused = json!({"error": {"code": -32601, "message": "unknown method _yi/changes"}});
    old.answer(Ask::Changes, &refused);
    let rows = old.rows();
    assert!(
        rows.first().is_some_and(|row| row.starts_with(" branch ")),
        "{rows:#?}"
    );
    assert!(old.has("this computer's Yi is older: update it to pick and commit from here"));
    Ok(())
}

/// Dies when a file Yi is writing goes with a commit nobody ticked it for, a drafted message still
/// says so after the person changed it, or a long piece is cut without its count.
#[test]
fn an_edited_file_waits_a_draft_is_marked_and_a_long_piece_says_its_rest()
-> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let mut answer = recorded("changes")?;
    let file = &mut answer["result"]["files"][0];
    let mut long = file.clone();
    file["editing"] = json!(true);
    let added: String = (1..=10).map(|n| format!("+日本 {n}\n")).collect();
    long["path"] = json!("long");
    long["hunks"] = json!([]);
    for (rows, shown) in [(9, true), (10, false)] {
        let patch: String = added
            .lines()
            .take(rows)
            .map(|line| format!("{line}\n"))
            .collect();
        long["patch"] = json!(format!(
            "--- /dev/null\n+++ b/long\n@@ -0,0 +1,{rows} @@\n{patch}"
        ));
        let mut next = answer.clone();
        next["result"]["id"] = json!(format!("{rows}"));
        if let Some(files) = next["result"]["files"].as_array_mut() {
            files.push(long.clone());
        }
        desk.answer(Ask::Changes, &next);
        let whole = desk
            .rows()
            .iter()
            .any(|row| row.ends_with(&format!("日本 {rows}")));
        assert_eq!(whole, shown, "{:#?}", desk.rows());
    }
    assert!(
        desk.has("     2 more lines · → opens"),
        "{:#?}",
        desk.rows()
    );
    desk.press("↓→");
    assert!(
        desk.rows().iter().any(|row| row.ends_with("日本 10")),
        "{:#?}",
        desk.rows()
    );
    let yis = "[ ] src/limit 日本.rs  Yi is still editing";
    assert!(
        desk.rows().iter().any(|row| row.starts_with(yis)),
        "{:#?}",
        desk.rows()
    );
    desk.press("d");
    let sent = desk.sent();
    let [(COMMIT_MESSAGE_METHOD, params)] = &sent[..] else {
        return Err(format!("{sent:?}").into());
    };
    let pieces = params["pieces"].as_array().ok_or("no pieces")?;
    assert_eq!(pieces.len(), 1, "{params}");
    assert_eq!(pieces[0]["path"], "long");
    desk.answer(Ask::Draft, &json!({"result": {"text": "Add 日本\n\nWhy."}}));
    let marked = |desk: &mut Desk| {
        desk.rows()
            .iter()
            .any(|row| row.contains(" drafted by Yi "))
    };
    assert!(marked(&mut desk), "{:#?}", desk.rows());
    desk.press("e!");
    assert!(!marked(&mut desk), "{:#?}", desk.rows());
    // A draft asked for again never goes over words typed while it was made.
    desk.press("⎋de?");
    desk.answer(Ask::Draft, &json!({"result": {"text": "Another"}}));
    let kept = desk.rows();
    let shows = |words: &str| kept.iter().any(|row| row.contains(words));
    assert!(shows("Why.!?") && !shows("Another"), "{kept:#?}");
    Ok(())
}
