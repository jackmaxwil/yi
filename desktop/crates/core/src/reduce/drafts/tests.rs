use serde_json::{Value, json};
use yi_types::draft::hash;

use super::{DraftAct, DraftId, DraftMsg};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn std::error::Error>>;

const TEXT: &str = "fn limit() {}\n// 日本\n";

fn id() -> DraftId {
    DraftId {
        thread: ThreadId::new("s"),
        path: "/repo/src/limit.rs".to_owned(),
    }
}

fn asks(effects: &[Effect]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let mut asks = Vec::new();
    for effect in effects {
        if let Effect::Wire(request) = effect {
            let line: Value = serde_json::from_str(&request.line)?;
            if line["method"] == "_yi/draft" {
                asks.push(line);
            }
        }
    }
    Ok(asks)
}

struct App(Model);

impl App {
    fn up(&mut self, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        let up = WireEvent::Up {
            at: Millis(at),
            server: "1".to_owned(),
            latency: None,
        };
        asks(&step(&mut self.0, Msg::Wire(up)))
    }

    fn act(&mut self, at: u64, act: DraftAct) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        step(&mut self.0, Msg::Draft(DraftMsg::Act(id(), act)));
        self.wait(at)
    }

    fn wait(&mut self, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        asks(&step(&mut self.0, Msg::Draft(DraftMsg::Now(Millis(at)))))
    }

    fn line(&mut self, line: Value) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        asks(&step(
            &mut self.0,
            Msg::Wire(WireEvent::Line(line.to_string())),
        ))
    }

    fn answer(
        &mut self,
        ask: &[Value],
        result: Value,
    ) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        let id = ask.first().ok_or("nothing was asked")?["id"].clone();
        self.line(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn draft(&self) -> Result<&super::Draft, Box<dyn std::error::Error>> {
        Ok(self.0.wire.drafts.get(&id()).ok_or("no draft")?)
    }
}

fn stands(text: &str, disk: &str, dirty: bool) -> Value {
    let disk = hash(disk.as_bytes());
    json!({"path": "src/limit.rs", "hash": hash(text.as_bytes()), "base": hash(TEXT.as_bytes()),
        "disk": disk, "dirty": dirty})
}

fn opened() -> Result<App, Box<dyn std::error::Error>> {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = app.act(1_000, DraftAct::Open)?;
    assert_eq!(ask.first().ok_or("no open")?["params"]["do"], "open");
    let mut whole = stands(TEXT, TEXT, false);
    whole["text"] = json!(TEXT);
    assert!(app.answer(&ask, whole)?.is_empty());
    assert!(app.act(1_000, DraftAct::Open)?.is_empty(), "asked once");
    Ok(app)
}

/// Dies with a preview taking the place of an open file in what a server watches, with one that
/// is then typed into or kept not watched, or with no preview at all from an older server.
#[test]
fn a_look_is_not_watched_until_it_is_kept_or_typed_into() -> Check {
    let did = |asks: &[Value]| -> Vec<String> {
        let did = asks.iter().map(|ask| ask["params"]["do"].as_str());
        did.flatten().map(str::to_owned).collect()
    };
    let mut whole = stands(TEXT, TEXT, false);
    whole["text"] = json!(TEXT);
    let looked = || -> Result<App, Box<dyn std::error::Error>> {
        let mut app = App(Model::default());
        app.up(1_000)?;
        let ask = app.act(1_000, DraftAct::Peek)?;
        assert_eq!(did(&ask), ["peek"]);
        app.answer(&ask, whole.clone())?;
        assert!(app.act(1_000, DraftAct::Peek)?.is_empty(), "asked once");
        assert_eq!(did(&app.up(1_500)?), ["peek"], "after a reconnect too");
        Ok(app)
    };
    looked()?;
    let mut kept = App(Model::default());
    kept.up(1_000)?;
    let ask = kept.act(1_000, DraftAct::Peek)?;
    kept.answer(&ask, whole.clone())?;
    let ask = kept.act(2_000, DraftAct::Open)?;
    assert_eq!(did(&ask), ["open"]);
    kept.answer(&ask, whole.clone())?;
    assert!(kept.act(2_000, DraftAct::Peek)?.is_empty());
    assert_eq!(did(&kept.up(3_000)?), ["open"], "a look at an open file");

    let mut typed = App(Model::default());
    typed.up(1_000)?;
    let ask = typed.act(1_000, DraftAct::Peek)?;
    typed.answer(&ask, whole)?;
    let mine = TEXT.replace("日本", "語");
    typed.act(2_000, DraftAct::Type(mine.clone()))?;
    let ask = typed.wait(2_200)?;
    assert_eq!(did(&ask), ["edit"]);
    typed.answer(&ask, stands(&mine, TEXT, true))?;
    assert_eq!(did(&typed.up(3_000)?), ["open"]);

    let mut older = App(Model::default());
    older.up(1_000)?;
    let ask = older.act(1_000, DraftAct::Peek)?;
    let id = ask.first().ok_or("no peek")?["id"].clone();
    let refused = json!({"code": -32602, "message": "_yi/draft: unknown variant `peek`"});
    older.line(json!({"jsonrpc": "2.0", "id": id, "error": refused}))?;
    assert_eq!(did(&older.wait(2_000)?), ["open"]);
    Ok(())
}

/// Dies with an ask a key, words held past half a second, or a splice that cuts a character.
#[test]
fn typing_is_sent_after_a_pause_and_at_least_every_half_second() -> Check {
    let mut app = opened()?;
    let typed = |n: usize| TEXT.replace("日本", &"語".repeat(n));
    let mut sent = Vec::new();
    for n in 1..=6 {
        let at = 2_000 + u64::try_from(n)? * 90;
        sent = app.act(at, DraftAct::Type(typed(n)))?;
        assert!(sent.is_empty(), "sent at {at}");
    }
    assert!(!app.draft()?.safe());
    assert!(app.wait(2_589)?.is_empty());
    sent.extend(app.wait(2_590)?);
    let params = &sent.first().ok_or("held past half a second")?["params"];
    assert_eq!(params["put"], "語".repeat(6));
    assert_eq!(params["hash"], hash(typed(6).as_bytes()));
    assert!(app.answer(&sent, stands(&typed(6), TEXT, true))?.is_empty());
    let draft = app.draft()?;
    assert!(draft.safe() && draft.dirty());
    assert_eq!(draft.kept, Some(Millis(2_590)));
    app.act(3_000, DraftAct::Type(typed(7)))?;
    assert_eq!(app.0.wire.drafts_due(Millis(3_100)), Some(Millis(50)));
    let out = app.wait(3_150)?;
    assert_eq!(out.len(), 1);
    // Typed while a slow answer is out: it has waited, so it goes with the answer.
    assert!(app.act(3_900, DraftAct::Type(typed(8)))?.is_empty());
    let next = app.answer(&out, stands(&typed(7), TEXT, true))?;
    let params = &next.first().ok_or("waited past the answer")?["params"];
    assert_eq!(params["hash"], hash(typed(8).as_bytes()));
    Ok(())
}

/// Dies with words lost to a dropped connection, a save sent before the words it saves, or a file
/// changed meanwhile written over.
#[test]
fn words_typed_offline_are_sent_on_return_and_a_save_waits_for_them() -> Check {
    let mut app = opened()?;
    let mine = TEXT.replace("limit", "mine");
    app.act(2_000, DraftAct::Type(mine.clone()))?;
    let sent = app.wait(2_200)?;
    assert_eq!(sent.len(), 1);
    let gone = WireEvent::Down {
        at: Millis(2_300),
        why: Down::Closed("gone".to_owned()),
    };
    step(&mut app.0, Msg::Wire(gone));
    assert!(
        app.act(2_400, DraftAct::Save)?.is_empty(),
        "nothing is asked offline"
    );
    assert_eq!(app.draft()?.text, mine);
    let again = app.up(9_000)?;
    assert_eq!(
        again.first().ok_or("not sent again")?["params"]["do"],
        "edit"
    );
    let save = app.answer(&again, stands(&mine, TEXT, true))?;
    assert_eq!(save.first().ok_or("no save")?["params"]["do"], "save");
    let mut refused = stands(&mine, "yi's", true);
    refused["theirs"] = json!("yi's");
    let look = app.answer(&save, refused.clone())?;
    if !look.is_empty() {
        app.answer(&look, refused)?;
    }
    let clash = app.draft()?.clash().ok_or("the change is not told")?;
    assert_eq!(clash.text.as_deref(), Some("yi's"));
    let keep = app.act(9_100, DraftAct::Keep)?;
    assert_eq!(
        keep.first().ok_or("no keep")?["params"]["disk"],
        hash(b"yi's")
    );
    Ok(())
}

/// Dies with another app's words not shown, or an app's own notice asked about again.
#[test]
fn a_notice_of_another_apps_words_shows_them() -> Check {
    let mut app = opened()?;
    let theirs = TEXT.replace("limit", "phone");
    let notice = |text: &str| {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s", "update":
            {"sessionUpdate": "_yi/draft_changed", "path": "src/limit.rs", "dirty": true,
             "disk": hash(TEXT.as_bytes()), "hash": hash(text.as_bytes())}}})
    };
    assert!(app.line(notice(TEXT))?.is_empty(), "nothing new");
    let look = app.line(notice(&theirs))?;
    let mut whole = stands(&theirs, TEXT, true);
    (whole["text"], whole["was"]) = (json!(theirs), json!(TEXT));
    let before = app.draft()?.stamp;
    app.answer(&look, whole)?;
    let draft = app.draft()?;
    assert_eq!(
        (draft.text.as_str(), draft.stamp),
        (theirs.as_str(), before + 1)
    );
    assert!(draft.dirty());
    Ok(())
}

/// Dies with "Yi changed this file" said of a file something else wrote, or not said of Yi's.
#[test]
fn a_file_that_moved_under_unsaved_words_waits_and_says_who_wrote_it() -> Check {
    for (wrote, by_yi) in [("src/limit.rs", true), ("src/other.rs", false)] {
        let mut app = opened()?;
        let mine = TEXT.replace("limit", "mine");
        app.act(2_000, DraftAct::Type(mine.clone()))?;
        let sent = app.wait(2_200)?;
        app.answer(&sent, stands(&mine, TEXT, true))?;
        app.line(
            json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s",
            "update": {"sessionUpdate": "_yi/event", "seq": 1, "event": {"type":
            "tool_execution_end", "toolCallId": "t", "toolName": "edit", "isError": false, "result":
            {"content": [], "details": {"patch": format!("--- a/{wrote}\n+++ b/{wrote}\n")}}}}}}),
        )?;
        let look = app.line(
            json!({"jsonrpc": "2.0", "method": "session/update", "params":
            {"sessionId": "s", "update": {"sessionUpdate": "_yi/draft_changed", "path":
            "src/limit.rs", "dirty": true, "disk": hash(b"theirs\n"), "hash":
            hash(mine.as_bytes())}}}),
        )?;
        let mut whole = stands(&mine, "theirs\n", true);
        whole["text"] = json!(mine);
        (whole["was"], whole["theirs"]) = (json!(TEXT), json!("theirs\n"));
        app.answer(&look, whole)?;
        let draft = app.draft()?;
        assert_eq!(draft.text, mine, "the words typed stay");
        assert_eq!(
            draft.clash().and_then(|c| c.text.as_deref()),
            Some("theirs\n")
        );
        assert_eq!(draft.by_yi, by_yi, "{wrote}");
        let status = app.0.wire.status(&id().thread);
        assert_eq!(status, crate::reduce::threads::Status::NeedsYou);
        // Settled in another app: a later write by something else is not Yi's.
        let look = app.line(
            json!({"jsonrpc": "2.0", "method": "session/update", "params":
            {"sessionId": "s", "update": {"sessionUpdate": "_yi/draft_changed", "path":
            "src/limit.rs", "dirty": true, "disk": hash(b"theirs\n"), "hash":
            hash(mine.as_bytes())}}}),
        )?;
        let mut settled = stands(&mine, "theirs\n", true);
        settled["base"] = settled["disk"].clone();
        (settled["text"], settled["was"]) = (json!(mine), json!("theirs\n"));
        app.answer(&look, settled)?;
        let draft = app.draft()?;
        assert!(draft.clash().is_none() && !draft.by_yi);
    }
    Ok(())
}

/// Dies with an old server's file open for typing, or its refusal asked for in a loop.
#[test]
fn an_older_server_shows_the_file_and_says_to_update_it() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = app.act(1_000, DraftAct::Open)?;
    let id = ask.first().ok_or("no open")?["id"].clone();
    let refused = json!({"code": -32601, "message": "unknown method"});
    let more = app.line(json!({"jsonrpc": "2.0", "id": id, "error": refused}))?;
    assert!(more.is_empty());
    let draft = app.draft()?;
    assert!(!draft.writable());
    let why = draft.read_only().ok_or("no reason")?;
    assert_eq!(
        why,
        "Yi on this computer is older than this app: update it there to edit files"
    );
    app.act(2_000, DraftAct::Type("x".to_owned()))?;
    assert!(app.wait(9_000)?.is_empty());
    Ok(())
}

/// Dies with the last words, or a save that waited behind them, left in an app that is quitting.
#[test]
fn leaving_sends_what_waits_for_a_pause_and_then_the_save() -> Check {
    let mut app = opened()?;
    let mine = TEXT.replace("limit", "mine");
    step(
        &mut app.0,
        Msg::Draft(DraftMsg::Act(id(), DraftAct::Type(mine.clone()))),
    );
    assert_eq!(app.0.wire.drafts.owed().count(), 1);
    let sent = asks(&step(&mut app.0, Msg::Draft(DraftMsg::Leave)))?;
    assert_eq!(sent.first().ok_or("nothing went")?["params"]["do"], "edit");
    step(&mut app.0, Msg::Draft(DraftMsg::Act(id(), DraftAct::Save)));
    let save = app.answer(&sent, stands(&mine, TEXT, true))?;
    assert_eq!(save.first().ok_or("no save")?["params"]["do"], "save");
    assert_eq!(app.0.wire.drafts.owed().count(), 1, "the save is still out");
    app.answer(&save, stands(&mine, &mine, false))?;
    assert_eq!(app.0.wire.drafts.owed().count(), 0);
    Ok(())
}

/// Dies with "keep mine" said over one version of the file taken as said over a later one.
#[test]
fn keeping_mine_names_the_file_that_was_on_screen() -> Check {
    let mut app = opened()?;
    let mine = TEXT.replace("limit", "mine");
    let ask = app.act(2_000, DraftAct::Type(mine.clone()))?;
    assert!(ask.is_empty());
    let ask = app.wait(2_150)?;
    let look = app.answer(&ask, stands(&mine, "first", true))?;
    let clash = app.draft()?.clash().ok_or("no clash")?;
    assert_eq!(clash.disk, Some(hash(b"first")));
    app.act(2_210, DraftAct::Keep)?;
    let mut whole = stands(&mine, "second", true);
    (whole["text"], whole["theirs"], whole["was"]) = (json!(mine), json!("second"), json!(TEXT));
    let keep = app.answer(&look, whole)?;
    let params = &keep.first().ok_or("no keep")?["params"];
    assert_eq!(
        (&params["do"], &params["disk"]),
        (&json!("keep"), &json!(hash(b"first")))
    );
    Ok(())
}

/// Dies with the person's own replace no edit of theirs, one that came with another app's words
/// taken for it, or a later change by someone else.
#[test]
fn a_replace_made_here_is_the_persons_own_edit() -> Check {
    let made = TEXT.replace("limit", "cap");
    let at = "fn ".len();
    let edit = |cut: usize, put: &str| yi_types::edits::Edit {
        id: "0".to_owned(),
        at,
        cut,
        put: put.to_owned(),
    };
    let undo = |text: &str| yi_types::edits::FileEdits {
        path: "src/limit.rs".to_owned(),
        hash: Some(hash(text.as_bytes())),
        edits: vec![edit("cap".len(), "limit")],
    };
    let shown = |app: &mut App, text: &str| -> Result<bool, Box<dyn std::error::Error>> {
        let ask = app.wait(1_000)?;
        let mut whole = stands(text, text, false);
        (whole["text"], whole["base"]) = (json!(text), json!(hash(text.as_bytes())));
        app.answer(&ask, whole)?;
        assert_eq!(app.draft()?.text, text);
        Ok(app.draft()?.own)
    };
    let thread = ThreadId::new("s");
    let mut app = opened()?;
    app.0.wire.drafts.mine(&thread, &[undo(&made)]);
    assert!(shown(&mut app, &made)?);
    app.act(1_000, DraftAct::Open)?;
    // Their words were in the file already, and come with the replace.
    let mut app = opened()?;
    let both = format!("{made}theirs\n");
    app.0.wire.drafts.mine(&thread, &[undo(&both)]);
    assert!(!shown(&mut app, &both)?);
    let mut app = opened()?;
    app.0
        .wire
        .drafts
        .mine(&ThreadId::new("another"), &[undo(&made)]);
    assert!(app.wait(1_000)?.is_empty(), "a file of another chat");
    Ok(())
}

/// Dies with a save dropped because its project restarted, or told as a refusal of Yi's: its
/// worker ended with the ask out.
#[test]
fn a_save_its_worker_did_not_answer_is_asked_again() -> Check {
    let mut app = opened()?;
    let mine = TEXT.replace("limit", "mine");
    app.act(2_000, DraftAct::Type(mine.clone()))?;
    let sent = app.wait(2_200)?;
    app.answer(&sent, stands(&mine, TEXT, true))?;
    let save = app.act(2_300, DraftAct::Save)?;
    let id = save.first().ok_or("no save")?["id"].clone();
    let ended = json!({"code": -32603, "message": yi_types::acp_update::LEFT_OPEN});
    let now = app.line(json!({"jsonrpc": "2.0", "id": id, "error": ended}))?;
    assert!(now.is_empty(), "the new worker is not there yet");
    assert_eq!(app.draft()?.refused, None);
    let again = app.wait(4_400)?;
    assert_eq!(again.first().ok_or("dropped")?["params"]["do"], "save");
    Ok(())
}
