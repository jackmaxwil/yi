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

mod press;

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
        app.state.link = crate::model::Link::Connected;
        let (outbound, _) = Outbound::capture();
        let session = SessionId("s-a".to_owned());
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::SessionDiff {
                session: session.clone(),
                scope: ReviewScope::default(),
                drawn: None,
                ui: Box::default(),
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

    /// Keys a person presses one by one, each with the last one's row on screen.
    fn press(&mut self, keys: &str) {
        for key in keys.chars() {
            self.rows();
            self.ahead(&key.to_string());
        }
    }

    /// Keys that all come in before the next draw.
    fn ahead(&mut self, keys: &str) {
        for key in keys.chars() {
            let code = match key {
                '↓' => KeyCode::Down,
                '→' => KeyCode::Right,
                '←' => KeyCode::Left,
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
        self.rows_in(100, 44)
    }

    fn rows_in(&mut self, width: u16, height: u16) -> Vec<String> {
        let theme = self.app.theme;
        let area = Rect::new(0, 0, width, height);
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

    /// The recorded answer under another id, changed as `change` says.
    fn look(&mut self, id: &str, change: impl FnOnce(&mut Value)) -> Result<(), Box<dyn Error>> {
        let mut answer = recorded("changes")?;
        answer["result"]["id"] = json!(id);
        change(&mut answer["result"]);
        self.answer(Ask::Changes, &answer);
        Ok(())
    }

    /// The same review of a folder on the branch the project's work lands on.
    fn on_main() -> Result<Self, Box<dyn Error>> {
        let mut desk = Self::told()?;
        desk.look("main", |answer| {
            answer["push"] = json!({"remote": "origin", "branch": "main", "main": true});
        })?;
        Ok(desk)
    }

    fn shows(&mut self, words: &str) -> bool {
        self.rows().iter().any(|row| row.contains(words))
    }

    fn drop_link(&mut self) {
        let gone = ClientEvent::Disconnected {
            reason: "gone".to_owned(),
        };
        self.app.reduce_client(&self.outbound, gone);
    }

    fn methods(&mut self) -> Vec<&'static str> {
        self.sent().into_iter().map(|(method, _)| method).collect()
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
    let narrow = desk.rows_in(60, 44);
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
    assert!(desk.shows("Committed "), "{:#?}", desk.rows());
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

/// Dies when the answer to a look asked for before the press, on its way already, or another app's
/// end clears what runs here, and a second press of `c` sends a second commit.
#[test]
fn a_look_on_its_way_lets_no_second_commit_in() -> Result<(), Box<dyn Error>> {
    let (outbound, sent) = Outbound::capture();
    let mut desk = Desk::told()?;
    (desk.outbound, desk.app.state.link) = (outbound, crate::model::Link::Connected);
    desk.press("eMine⎋c");
    let mut ended: Value = serde_json::from_str(TOLD.lines().last().ok_or("no end")?)?;
    ended["running"] = json!(false);
    let ended = json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s-a", "update": ended}});
    for _queued_then_sent in 0..2 {
        desk.answer(Ask::Changes, &recorded("changes")?);
        let frame = ClientEvent::Frame(ended.clone());
        desk.app.reduce_client(&desk.outbound, frame);
        assert!(desk.has("Committing…  x stop"), "{:#?}", desk.rows());
        desk.press("c");
        desk.app.ask_commits(&desk.outbound);
    }
    let commits = sent
        .try_iter()
        .filter(|frame| frame.contains(COMMIT_METHOD));
    assert_eq!(commits.count(), 1);
    // Its answer went missing, so the next look says again what runs.
    desk.app.pending.clear();
    desk.answer(Ask::Changes, &recorded("changes")?);
    assert!(!desk.has("Committing…  x stop"));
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
    assert!(desk.shows("│Mine"), "{:#?}", desk.rows());
    Ok(())
}

/// Dies when the main branch goes away unasked, or a piece is put back that the cursor has left or
/// that changed under it.
#[test]
fn the_main_branch_and_a_put_back_each_take_a_yes() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::on_main()?;
    desk.press("eAll⎋p");
    assert_eq!(desk.sent(), []);
    let asks =
        "Push to origin/main? The project's work lands there. y pushes · any other key cancels";
    assert!(said(&desk.rows(), asks), "{:#?}", desk.rows());
    desk.press("y");
    assert_eq!(desk.methods(), [COMMIT_METHOD]);
    let committed = Ask::Commit(Some(Some("main".to_owned())));
    desk.answer(committed, &recorded("commit")?);
    let branch = recorded("changes")?["result"]["branch"].clone();
    let push = json!({"confirm": "main", "branch": branch});
    assert_eq!(desk.sent(), [(PUSH_METHOD, push)]);
    let mut desk = Desk::told()?;
    desk.press("↓u↓u");
    assert_eq!(desk.sent(), []);
    desk.press("y");
    let hunk = &recorded("changes")?["result"]["files"][0]["hunks"][1];
    let back = json!({"path": "src/limit 日本.rs", "id": hunk});
    assert_eq!(desk.sent(), [(yi_types::lane::REVERT_HUNK_METHOD, back)]);
    desk.press("u");
    desk.look("moved", |answer| {
        answer["files"][0]["hunks"][1] = json!("another piece");
    })?;
    desk.press("y");
    assert_eq!(desk.sent(), [], "the piece moved before the yes");
    assert!(desk.has("That piece changed, so nothing was put back."));
    Ok(())
}

/// Dies when work left out of a commit keeps that commit from being pushed, or a yes to the main
/// branch commits what is left in place of pushing what was made.
#[test]
fn a_made_commit_is_pushed_past_what_was_left_out() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.look("ahead", |answer| {
        answer["push"] = json!({"remote": "origin", "branch": "work", "ahead": 1});
    })?;
    desk.press("p");
    assert_eq!(desk.sent(), [], "a ticked piece was left behind");
    desk.answer(
        Ask::Push,
        &json!({"result": {"confirm": "work", "output": ""}}),
    );
    let asks =
        "Push to origin/work? The project's work may land there. p pushes · any other key cancels";
    assert!(said(&desk.rows(), asks), "{:#?}", desk.rows());
    desk.press("p");
    let branch = recorded("changes")?["result"]["branch"].clone();
    let push = json!({"confirm": "work", "branch": branch});
    assert_eq!(desk.sent(), [(PUSH_METHOD, push)]);
    desk.answer(
        Ask::Push,
        &json!({"result": {"pushed": "origin/work", "output": ""}}),
    );
    desk.press(" p");
    let push = json!({"confirm": null, "branch": branch});
    assert_eq!(desk.sent(), [(PUSH_METHOD, push)]);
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
        let whole = desk.shows(&format!("日本 {rows}"));
        assert_eq!(whole, shown, "{:#?}", desk.rows());
    }
    assert!(
        desk.has("     2 more lines · → opens"),
        "{:#?}",
        desk.rows()
    );
    desk.press("↓→");
    assert!(desk.shows("日本 10"), "{:#?}", desk.rows());
    let yis = "[ ] src/limit 日本.rs  Yi is still editing";
    assert!(desk.shows(yis), "{:#?}", desk.rows());
    desk.press("d");
    let sent = desk.sent();
    let [(COMMIT_MESSAGE_METHOD, params)] = &sent[..] else {
        return Err(format!("{sent:?}").into());
    };
    let pieces = params["pieces"].as_array().ok_or("no pieces")?;
    assert_eq!(pieces.len(), 1, "{params}");
    assert_eq!(pieces[0]["path"], "long");
    desk.answer(Ask::Draft, &json!({"result": {"text": "Add 日本\n\nWhy."}}));
    assert!(desk.shows(" drafted by Yi "), "{:#?}", desk.rows());
    // A draft asked for again never goes over words typed while it was made.
    desk.press("de!");
    assert!(!desk.shows(" drafted by Yi "), "{:#?}", desk.rows());
    desk.answer(Ask::Draft, &json!({"result": {"text": "Another"}}));
    assert!(desk.shows("Why.!") && !desk.shows("Another"));
    Ok(())
}

/// Whether `words` are in `rows`, over however many of them.
fn said(rows: &[String], words: &str) -> bool {
    let flat = |text: &str| -> String { text.split_whitespace().collect() };
    flat(&rows.concat()).contains(&flat(words))
}

/// Dies when the end of a refusal, a note or what a stopped commit waits for is past the pane's
/// edge, or a wide character is counted as one cell.
#[test]
fn every_word_of_a_refusal_and_a_note_is_in_the_pane() -> Result<(), Box<dyn Error>> {
    const WIDE: u16 = 44;
    let mut desk = Desk::told()?;
    let mut answer = recorded("changes")?;
    let why =
        "日本語の説明がここに長く続きますので折り返しが必要です and `git merge --abort` stops it";
    answer["result"]["id"] = json!("refused");
    answer["result"]["refused"] = json!(why);
    answer["result"]["note"] = json!("This list covers the whole repository, not this folder");
    answer["result"]["files"][0]["note"] =
        json!("[… 9 bytes 日本語の説明がここに長く続きます, last]");
    desk.answer(Ask::Changes, &answer);
    let notice = "Run `git reset -- 'a 日本.txt'` in the folder before the next commit";
    desk.answer(
        Ask::Commit(None),
        &json!({"result": {"sha": "0123456789", "output": "", "note": notice}}),
    );
    let rows = desk.rows_in(WIDE, 80);
    for words in [why, "not this folder", "長く続きます, last]", notice] {
        assert!(said(&rows, words), "{words}\n{rows:#?}");
    }
    let waits = "日本\nStopping: a hook may still put files back, so it has up to 15 s to end.";
    let run = json!({"doing": "commit", "running": true, "output": waits});
    let session = desk.session.clone();
    desk.app
        .commit_changed(&session, serde_json::from_value(run)?);
    let running = desk.rows_in(WIDE, 80);
    assert!(said(&running, waits), "{running:#?}");
    let over = (rows.iter().skip(1).chain(running.iter().skip(1)))
        .find(|row| ratatui::text::Line::raw(row.as_str()).width() > usize::from(WIDE));
    assert_eq!(over, None);
    Ok(())
}

/// A change of `files` files, each of three pieces: short, wrapped, and longer than is shown.
fn large(files: usize) -> Value {
    let long: String = (1..=40).map(|n| format!("+日本 {n}\n")).collect();
    let wide = "wörd ".repeat(60);
    let patch = |path: &str| {
        format!(
            "--- a/{path}\n+++ b/{path}\n@@ -1,1 +1,2 @@\n # a\n+b\n@@ -20,0 +21,2 @@\n+{wide}\n+c\n@@ -40,0 +43,40 @@\n{long}"
        )
    };
    let file = |n: usize| {
        let ext = ["rs", "md"][n % 2];
        let path = format!("日本/{n}.{ext}");
        json!({
            "path": path, "id": format!("f{n}"), "state": "modified", "added": 43, "removed": 0,
            "hunks": [format!("{n}a"), format!("{n}b"), format!("{n}c")],
            "patch": patch(&path), "note": "It can now be run as a program."
        })
    };
    let files: Vec<Value> = (0..files).map(file).collect();
    json!({"result": {
        "id": format!("large {}", files.len()), "total": files.len(), "branch": "work", "files": files
    }})
}

/// Dies when a key, or a new answer, draws again the pieces that did not move: its cost would grow
/// with the change.
#[test]
fn a_key_draws_no_piece_again() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::new();
    desk.answer(Ask::Changes, &large(4));
    desk.press("↓↓↓→");
    let before = desk.rows_in(60, 400);
    let has = |words: &str| before.iter().filter(|row| row.ends_with(words)).count();
    assert_eq!((has("日本 40"), has("32 more lines · → opens")), (1, 3));
    let Some(diff) = desk.app.state.diffs.get_mut(&desk.session) else {
        return Err("no diff".into());
    };
    for file in diff
        .commit
        .shown
        .iter_mut()
        .flat_map(|shown| &mut shown.files)
    {
        file.patch = file.patch.replace("日本", "drawn again");
    }
    desk.ahead("↓");
    let after = desk.rows_in(60, 400);
    assert!(
        !after.iter().any(|row| row.contains("drawn again")),
        "{after:#?}"
    );
    desk.ahead("↑");
    assert_eq!(desk.rows_in(60, 400), before);
    let mut next = large(4);
    let file = &mut next["result"]["files"][1];
    let patch = file["patch"].as_str().ok_or("no patch")?;
    file["patch"] = json!(patch.replace("日本", "moved").replace("@@ -40,", "@@ -41,"));
    next["result"]["id"] = json!("next");
    let file = &mut next["result"]["files"][2];
    let patch = file["patch"].as_str().ok_or("no patch")?;
    file["patch"] = json!(patch.replace("日本", "drawn again"));
    desk.answer(Ask::Changes, &next);
    let after = desk.rows_in(60, 400);
    let has = |words: &str| after.iter().any(|row| row.contains(words));
    assert!(has("moved") && !has("drawn again"), "{after:#?}");
    Ok(())
}

/// Dies when an app says nothing of the branch it shows, so the host commits on another; when a
/// draft cannot be stopped; or when what a commit left to do is forgotten once it is pushed.
#[test]
fn the_shown_branch_goes_along_and_a_draft_stops() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.look("on work", |answer| {
        answer["branch"] = json!("wörk");
        answer["push"] = json!({"remote": "origin", "branch": "wörk"});
    })?;
    desk.press("d");
    assert!(desk.shows("x stop drafting"));
    desk.press("x");
    assert_eq!(desk.methods(), [COMMIT_MESSAGE_METHOD, COMMIT_STOP_METHOD]);
    desk.answer(Ask::Draft, &json!({"result": {"reason": "Stopped."}}));
    desk.press("eAll⎋p");
    let sent = desk.sent();
    let [(COMMIT_METHOD, params)] = &sent[..] else {
        return Err(format!("{sent:?}").into());
    };
    assert_eq!(params["branch"], "wörk");
    let made = json!({"result": {"sha": "0123456789", "output": "", "note": "Do this."}});
    desk.answer(Ask::Commit(Some(None)), &made);
    let push = json!({"confirm": null, "branch": "wörk"});
    assert_eq!(desk.sent(), [(PUSH_METHOD, push)]);
    let pushed = json!({"result": {"pushed": "origin/wörk", "output": ""}});
    desk.answer(Ask::Push, &pushed);
    assert!(
        desk.has("Do this.") && desk.has("Pushed to origin/wörk."),
        "{:#?}",
        desk.rows()
    );
    Ok(())
}

/// Dies when a host updated while the review was open is still taken for the older one.
#[test]
fn a_host_that_came_back_is_asked_again() {
    let mut desk = Desk::new();
    let refused = json!({"error": {"code": -32601, "message": "unknown method _yi/changes"}});
    desk.answer(Ask::Changes, &refused);
    let older = |desk: &Desk| {
        let diff = desk.app.state.diffs.get(&desk.session);
        diff.is_some_and(|diff| diff.commit.older)
    };
    assert!(older(&desk));
    let up = crate::client::ClientEvent::Connected;
    desk.app.reduce_client(&desk.outbound, up);
    assert!(!older(&desk));
}

/// Dies with main's way in shown in every view of a review but the first one, whose uncommitted
/// files are what holds it back, or with a commit's keys taking the key it names.
#[test]
fn main_moving_on_is_told_over_the_uncommitted_files() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let up = ClientEvent::Connected;
    desk.app.reduce_client(&desk.outbound, up);
    desk.app.diff_mut(&desk.session).bring.stands = Some(yi_types::settle::BringResult {
        from: "main".to_owned(),
        into: "yi/1".to_owned(),
        ..Default::default()
    });
    let moved = "main has moved on · b bring it into this chat";
    let rows = desk.rows();
    let at = |words: &str| rows.iter().position(|row| row.contains(words));
    let (told, file) = (at(moved).ok_or("not told")?, at("src/limit 日本.rs"));
    assert!(told < file.ok_or("no file")?, "{rows:#?}");
    let narrow = desk.rows_in(34, 60);
    assert!(
        narrow.iter().any(|row| row.ends_with("chat")),
        "{narrow:#?}"
    );
    desk.press("b");
    let (outbound, sent) = Outbound::capture();
    desk.app.send_brings(&outbound);
    let ask: Value = serde_json::from_str(&sent.try_recv()?)?;
    assert_eq!(
        (&ask["method"], &ask["params"]["do"]),
        (&json!("_yi/bring"), &json!("start"))
    );
    Ok(())
}

/// Dies with a commit, which moves no file on disk, missing from a timeline that is open.
#[test]
fn a_commit_that_ended_has_an_open_timeline_read_again() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    desk.app
        .reduce_client(&desk.outbound, ClientEvent::Connected);
    desk.app.open_timeline("/r/a é.txt", "/r".to_owned());
    let editor = desk.app.editors().next().ok_or("no editor")?;
    editor.draft.session = Some(desk.session.clone());
    editor.draft.stopped = None;
    let id = editor.draft.id;
    let (outbound, sent) = Outbound::capture();
    let lists = |desk: &mut Desk| {
        desk.app.pump_pasts(&outbound, std::time::Instant::now());
        sent.try_iter().count()
    };
    assert_eq!(lists(&mut desk), 1, "it opens");
    desk.app
        .past_answered(id, &json!({"result": {"rows": [], "total": 0}}));
    let run = |running: bool| yi_types::commit::CommitRun {
        running,
        ..Default::default()
    };
    desk.app.commit_changed(&desk.session.clone(), run(true));
    assert_eq!(lists(&mut desk), 0, "nothing is made yet");
    desk.app.commit_changed(&desk.session.clone(), run(false));
    assert_eq!(lists(&mut desk), 1);
    Ok(())
}

/// Dies when the uncommitted view gives its keys or a paste to a comment it does not draw, or a
/// comment asked for from the palette there opens on a line nobody can see.
#[test]
fn a_comment_is_typed_only_where_its_line_is_drawn() -> Result<(), Box<dyn Error>> {
    let mut desk = Desk::told()?;
    let session = desk.session.clone();
    let file = || crate::model::FileDiff {
        patch: "--- a/ü.rs\n+++ b/ü.rs\n@@ -0,0 +1,1 @@\n+let ü = 1;\n".to_owned(),
        added: 1,
        removed: 0,
        tracked: true,
        serving: None,
        turn: 0,
    };
    let mut early = Desk::new();
    for desk in [&mut desk, &mut early] {
        let diff = desk.app.diff_mut(&session);
        diff.insert("ü.rs".to_owned(), file());
    }
    desk.press("⏎");
    assert!(desk.app.diff_mut(&session).comments.at.is_none());
    desk.press("e");
    desk.app.paste("Ändert\ndas".to_owned());
    let kept = desk.app.diff_mut(&session).commit.message.text();
    assert_eq!(kept, "Ändert\ndas");
    desk.press("⎋");
    let (outbound, _) = Outbound::capture();
    desk.app.comment_on_review(&outbound);
    let on = desk.app.diff_mut(&session).comments.at.clone();
    let on = on.ok_or("no line was picked")?;
    assert_eq!((on.path.as_str(), on.line), ("ü.rs", 1));
    let rows = desk.rows();
    assert!(said(&rows, "↵ comment on it"), "{rows:#?}");
    // The work that turns up later does not take the view from under the comment.
    early.press("⏎⏎why ü?");
    early.answer(Ask::Changes, &recorded("changes")?);
    let rows = early.rows();
    assert!(said(&rows, "why ü?"), "{rows:#?}");
    Ok(())
}
