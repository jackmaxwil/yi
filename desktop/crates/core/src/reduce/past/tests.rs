use serde_json::{Value, json};
use yi_types::draft::{GONE, hash};

use super::stand_in::{TEXT, answer, unknown};
use super::{Against, PastAct};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::reduce::drafts::{DraftAct, DraftId, DraftMsg};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn std::error::Error>>;
type Asks = Result<Vec<Value>, Box<dyn std::error::Error>>;

fn id() -> DraftId {
    DraftId {
        thread: ThreadId::new("s"),
        path: "/repo/src/limit.rs".to_owned(),
    }
}

struct App(Model);

impl App {
    fn step(&mut self, msg: Msg) -> Asks {
        let mut asks = Vec::new();
        for effect in step(&mut self.0, msg) {
            if let Effect::Wire(request) = effect {
                asks.push(serde_json::from_str(&request.line)?);
            }
        }
        Ok(asks)
    }

    fn line(&mut self, line: &Value) -> Asks {
        self.step(Msg::Wire(WireEvent::Line(line.to_string())))
    }

    fn up(&mut self, at: u64) -> Asks {
        let up = WireEvent::Up {
            at: Millis(at),
            server: "1".to_owned(),
            latency: None,
        };
        self.step(Msg::Wire(up))
    }

    /// Does `act` and answers what it asks from the recording, until nothing more is asked.
    fn act(&mut self, act: PastAct) -> Asks {
        let mut out = self.step(Msg::Past(id(), act))?;
        let mut asked = Vec::new();
        while let Some(ask) = out.pop() {
            let mut told = answer(&ask).ok_or_else(|| format!("not recorded: {ask}"))?;
            told["id"] = ask["id"].clone();
            out.extend(self.line(&told)?);
            asked.push(ask);
        }
        Ok(asked)
    }

    fn open(&self) -> Result<&super::Timeline, Box<dyn std::error::Error>> {
        Ok(self.0.wire.pasts.get(&id()).ok_or("no timeline")?)
    }

    fn text(&self) -> &str {
        self.0
            .wire
            .drafts
            .get(&id())
            .map_or("", |draft| &draft.text)
    }

    /// Asks how the file stands and answers with `result`.
    fn opened(result: &Value) -> Result<App, Box<dyn std::error::Error>> {
        let mut app = App(Model::default());
        app.up(1_000)?;
        app.step(Msg::Draft(DraftMsg::Act(id(), DraftAct::Open)))?;
        let asks = app.step(Msg::Draft(DraftMsg::Now(Millis(1_000))))?;
        let ask = asks.first().ok_or("no open")?;
        app.line(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": result}))?;
        Ok(app)
    }

    fn holds() -> Result<App, Box<dyn std::error::Error>> {
        let hash = hash(TEXT.as_bytes());
        Self::opened(
            &json!({"path": "src/limit.rs", "hash": hash, "base": hash, "disk": hash,
            "dirty": false, "text": TEXT}),
        )
    }
}

/// Dies with this app's asks no longer the ones the server was recorded answering, or a picked
/// version put anywhere but among the file's unsaved words.
#[test]
fn a_recorded_timeline_is_read_and_its_oldest_version_goes_back_unsaved() -> Check {
    let mut app = App::holds()?;
    let asked = app.act(PastAct::Open)?;
    assert_eq!(asked.len(), 2, "the list, then the first change");
    let rows = app.open()?.past.rows();
    let kinds: Vec<String> = rows.iter().map(|row| row.title.clone()).collect();
    assert_eq!(
        kinds.first().map(String::as_str),
        Some("Saved in an editor")
    );
    assert_eq!(kinds.len(), 4);
    app.act(PastAct::Pick(3))?;
    let shown = app.open()?.past.patch().ok_or("no patch")??;
    assert!(
        shown
            .patch
            .as_deref()
            .is_some_and(|patch| patch.contains("+fn limit() {"))
    );
    app.act(PastAct::Compare(Against::Now))?;
    let shown = app.open()?.past.patch().ok_or("no patch")??;
    assert!(
        shown
            .patch
            .as_deref()
            .is_some_and(|patch| patch.contains("+    take(n)"))
    );
    app.act(PastAct::Restore)?;
    assert_eq!(app.text(), "fn limit() {\n    // 日本\n}\n");
    assert!(app.open().is_err(), "the text shows again");
    let draft = app.0.wire.drafts.get(&id()).ok_or("no draft")?;
    assert!(draft.dirty(), "a restore saves nothing");
    assert!(draft.own, "it is the person's to undo");
    let asks = app.step(Msg::Draft(DraftMsg::Now(Millis(1_200))))?;
    let asks = [asks, app.step(Msg::Draft(DraftMsg::Now(Millis(1_400))))?].concat();
    assert_eq!(asks.first().ok_or("never kept")?["params"]["do"], "edit");
    Ok(())
}

/// Dies with a deleted file's timeline unable to bring it back, or a file only shown for another
/// reason typed over.
#[test]
fn only_a_gone_file_is_brought_back() -> Check {
    for (why, back) in [(GONE, true), ("it is not text", false)] {
        let mut app = App::opened(&json!({"path": "src/limit.rs", "hash": hash(b""),
            "dirty": false, "text": "", "readOnly": why}))?;
        app.act(PastAct::Open)?;
        app.act(PastAct::Pick(3))?;
        app.act(PastAct::Restore)?;
        assert_eq!(!app.text().is_empty(), back);
        if !back {
            let said = app.open()?.said.as_deref();
            assert_eq!(said, Some("This file only shows here: it is not text"));
        }
    }
    Ok(())
}

/// Dies with an older server's timeline spinning, asked again and again, or a raw error shown.
#[test]
fn an_older_server_says_what_to_do_and_is_asked_once() -> Check {
    let mut app = App::holds()?;
    let asks = app.step(Msg::Past(id(), PastAct::Open))?;
    let more = app.line(&unknown(asks.first().ok_or("nothing asked")?))?;
    assert!(more.is_empty());
    let older =
        "Yi on this computer is older than this app: update it there to see a file's timeline";
    assert_eq!(app.open()?.past.instead(), Some(older));
    assert!(
        app.step(Msg::Draft(DraftMsg::Now(Millis(9_000))))?
            .is_empty()
    );
    let asks = app.step(Msg::Past(id(), PastAct::Who(0)))?;
    app.line(&unknown(asks.first().ok_or("nobody asked who")?))?;
    let wrote = app.0.wire.pasts.wrote(&id()).ok_or("nothing said")?;
    assert_eq!(wrote.said.as_deref(), Some(older));
    Ok(())
}

/// Dies with a busy worker's refusal taken for the answer, asked again at once, or an ask lost with
/// the connection never made again.
#[test]
fn an_ask_nobody_answered_is_made_again_later() -> Check {
    let mut app = App::holds()?;
    let asks = app.step(Msg::Past(id(), PastAct::Open))?;
    let id_of = |asks: &[Value]| Some(asks.first()?["id"].clone());
    let busy = json!({"jsonrpc": "2.0", "id": id_of(&asks),
        "error": {"code": -32000, "message": "busy"}});
    assert!(app.line(&busy)?.is_empty());
    let due = app.0.wire.drafts_due(Millis(1_000));
    assert_eq!(due, Some(Millis(2_000)), "the window wakes for it");
    assert!(
        app.step(Msg::Draft(DraftMsg::Now(Millis(2_999))))?
            .is_empty()
    );
    let again = app.step(Msg::Draft(DraftMsg::Now(Millis(3_000))))?;
    assert_eq!(again.first().ok_or("never again")?["params"]["do"], "list");
    let down = WireEvent::Down {
        at: Millis(4_000),
        why: Down::Closed("gone".to_owned()),
    };
    app.step(Msg::Wire(down))?;
    let asks = app.up(5_000)?;
    let lists = asks.iter().filter(|ask| ask["method"] == "_yi/history");
    assert_eq!(lists.count(), 1);
    Ok(())
}

/// Dies with a file only looked at, as a search's preview is, still unwatched once its timeline
/// shows: another app's save would never reach the list.
#[test]
fn a_file_looked_at_is_watched_once_its_timeline_shows() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    app.step(Msg::Draft(DraftMsg::Act(id(), DraftAct::Peek)))?;
    let asks = app.step(Msg::Draft(DraftMsg::Now(Millis(1_000))))?;
    let ask = asks.first().ok_or("no look")?;
    assert_eq!(ask["params"]["do"], "peek");
    let hash = hash(TEXT.as_bytes());
    let stands = json!({"path": "src/limit.rs", "hash": hash, "base": hash, "disk": hash,
        "dirty": false, "text": TEXT});
    app.line(&json!({"jsonrpc": "2.0", "id": ask["id"], "result": stands}))?;
    app.act(PastAct::Open)?;
    let asks = app.step(Msg::Draft(DraftMsg::Now(Millis(1_100))))?;
    assert_eq!(asks.first().ok_or("not asked for")?["params"]["do"], "open");
    Ok(())
}

/// Dies with the list left as it was when the file moved, by another app's save or a step.
#[test]
fn a_file_that_moved_has_its_timeline_read_again() -> Check {
    let mut app = App::holds()?;
    app.act(PastAct::Open)?;
    let moved = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s",
        "update": {"sessionUpdate": "_yi/draft_changed", "path": "src/limit.rs", "dirty": false,
            "disk": "00", "hash": "00"}}});
    let asks = app.line(&moved)?;
    let lists = asks.iter().filter(|ask| ask["params"]["do"] == "list");
    assert_eq!(lists.count(), 1);
    assert_eq!(
        app.open()?.past.rows().len(),
        4,
        "the rows stay until it answers"
    );
    Ok(())
}

/// Dies with a commit made in Yi, which moves no file on disk, missing from the timeline that is
/// open beside it until something else is done to the file.
#[test]
fn a_commit_that_ended_has_the_open_timeline_read_again() -> Check {
    let mut app = App::holds()?;
    app.act(PastAct::Open)?;
    for (running, lists) in [(true, 0), (false, 1)] {
        let told = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s",
            "update": {"sessionUpdate": "_yi/commit_changed", "doing": "commit",
                "running": running}}});
        let asks = app.line(&told)?;
        let asked = asks.iter().filter(|ask| ask["params"]["do"] == "list");
        assert_eq!(asked.count(), lists, "running: {running}");
    }
    assert_eq!(app.open()?.past.rows().len(), 4, "the rows stay");
    Ok(())
}

/// Dies with a line asked about by the number the typed text gives it, a typed line said to be
/// another's, or what was said kept over a text that moved.
#[test]
fn a_line_is_asked_about_as_the_file_on_disk_numbers_it() -> Check {
    let mut app = App::holds()?;
    let typed = DraftAct::Type(format!("// first\n{TEXT}"));
    app.step(Msg::Draft(DraftMsg::Act(id(), typed)))?;
    let said = |app: &App| app.0.wire.pasts.wrote(&id()).cloned();
    assert!(app.step(Msg::Past(id(), PastAct::Who(0)))?.is_empty());
    let wrote = said(&app).ok_or("nothing said")?;
    assert_eq!(
        (wrote.line, wrote.said.as_deref()),
        (1, Some("Yours, not saved yet"))
    );
    let asked = app.act(PastAct::Who(1))?;
    assert_eq!(
        asked.first().ok_or("nobody asked")?["params"]["lines"],
        json!([1])
    );
    let wrote = said(&app).ok_or("nothing said")?;
    assert_eq!(wrote.line, 2);
    let words = wrote.said.ok_or("no answer")?;
    assert!(words.contains("Saved in an editor"), "{words}");
    app.step(Msg::Draft(DraftMsg::Act(
        id(),
        DraftAct::Type(TEXT.to_owned()),
    )))?;
    assert_eq!(said(&app), None);
    Ok(())
}
