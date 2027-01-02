use serde_json::{Value, json};
use yi_types::draft::hash;

use yi_types::settle::{BringAsk, Side};
use yi_types::settle_screen::{CHAT_FULL, Screen};

use super::{Bring, DraftAct, DraftId, DraftMsg, MergeAsk, SettleAct};
use crate::feed::SourceCmd;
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

    let mut settled = App(Model::default());
    settled.up(1_000)?;
    let ask = settled.act(1_000, DraftAct::Peek)?;
    settled.answer(&ask, whole.clone())?;
    let ask = settled.act(2_000, DraftAct::Settle(SettleAct::Open))?;
    assert_eq!(did(&ask), ["open"], "settling is no passing look");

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

/// A server that settles and brings, for a file that moved under the words.
struct Settles {
    app: App,
    host: super::stand_in::Host,
    at: u64,
}

impl Settles {
    fn new(older: bool) -> Result<Settles, Box<dyn std::error::Error>> {
        let mut app = App(Model::default());
        app.up(1_000)?;
        let host = super::stand_in::Host::on(&id(), "src/limit.rs", TEXT);
        let mut it = Settles {
            app,
            host,
            at: 1_000,
        };
        it.host.older = older;
        it.act(DraftAct::Open);
        it.act(DraftAct::Type(TEXT.replace("limit", "mine")));
        it.host
            .yi_writes(&mut it.app.0, &TEXT.replace("limit", "theirs"));
        it.act(DraftAct::Settle(SettleAct::Open));
        Ok(it)
    }

    fn act(&mut self, act: DraftAct) {
        let mut effects = step(&mut self.app.0, Msg::Draft(DraftMsg::Act(id(), act)));
        self.at += 1_000;
        let now = Msg::Draft(DraftMsg::Now(Millis(self.at)));
        effects.extend(step(&mut self.app.0, now));
        self.host.answer(&mut self.app.0, effects);
    }

    fn left(&self) -> Option<usize> {
        let screen = self.app.draft().ok()?.settling()?.screen.as_ref()?;
        Some(screen.left())
    }
}

/// Dies with a clash the app does not hold an answer for saved over, words typed among the
/// clashes that never reach the server, or a screen left up once the file is written.
#[test]
fn a_clash_is_settled_and_only_then_saved() -> Check {
    let mut it = Settles::new(false)?;
    assert_eq!(it.left(), Some(1));
    let theirs = it.host.disk.clone();
    it.act(DraftAct::Save);
    assert_eq!(it.host.disk, theirs, "saved with one open");
    it.act(DraftAct::Settle(SettleAct::Pick(Side::Both)));
    let both = "fn mine() {}\nfn theirs() {}\n// 日本\n";
    assert_eq!((it.left(), it.app.draft()?.text.as_str()), (Some(0), both));
    let own = both.replace("mine", "both");
    it.act(DraftAct::Type(own.clone()));
    it.act(DraftAct::Settle(SettleAct::Open));
    assert_eq!(it.left(), Some(0), "typing keeps it settled");
    it.act(DraftAct::Save);
    it.act(DraftAct::Open);
    assert_eq!(it.host.disk, own);
    assert!(it.app.draft()?.settling().is_none(), "back to the text");
    Ok(())
}

/// Dies with words another app typed into an answer taken away by a press made here before they
/// were on screen, or with the screen left as it was.
#[test]
fn a_press_over_words_not_yet_seen_shows_them_and_takes_none() -> Check {
    let mut it = Settles::new(false)?;
    it.act(DraftAct::Settle(SettleAct::Pick(Side::Both)));
    let typed = it.host.text.replace("theirs", "PRECIOUS");
    it.host.types(&typed);
    it.act(DraftAct::Settle(SettleAct::Pick(Side::Theirs)));
    assert_eq!(it.host.text, typed);
    let draft = it.app.draft()?;
    assert_eq!(draft.text, typed);
    let screen = draft.settling().and_then(|clashes| clashes.screen.as_ref());
    let shown = screen.and_then(Screen::shown).ok_or("no clash on screen")?;
    assert_eq!(shown.piece.now, "fn mine() {}\nfn PRECIOUS() {}\n");
    it.act(DraftAct::Settle(SettleAct::Pick(Side::Theirs)));
    assert_eq!(it.host.text, it.host.disk, "a second press, with them seen");
    Ok(())
}

/// Dies with a version from the timeline put over a clash nobody answered, or never put back at
/// all once every one is.
#[test]
fn a_version_goes_back_only_once_the_clashes_are_settled() -> Check {
    let mut it = Settles::new(false)?;
    let words = it.app.draft()?.text.clone();
    let why = it.app.0.wire.drafts.put_back(&id(), "old\n".to_owned());
    let settle = "This file changed under your text. Settle that first, then go back to a version.";
    assert_eq!(why, Err(settle.to_owned()));
    assert_eq!(
        (it.left(), it.app.draft()?.text.as_str()),
        (Some(1), &*words)
    );
    it.act(DraftAct::Settle(SettleAct::Pick(Side::Both)));
    let put = it.app.0.wire.drafts.put_back(&id(), "old\n".to_owned());
    assert_eq!((put, it.left()), (Ok(()), None));
    it.act(DraftAct::Save);
    it.act(DraftAct::Open);
    assert_eq!(it.host.disk, "old\n");
    Ok(())
}

/// Dies with an older server's refusal left as a screen that never fills, or said in its code.
#[test]
fn an_older_server_leaves_the_two_answers_and_says_why() -> Check {
    let mut it = Settles::new(true)?;
    let draft = it.app.draft()?;
    assert!(draft.settling().is_none() && draft.clash().is_some());
    let said = draft.said.clone().unwrap_or_default();
    assert_eq!(
        said,
        "Yi on this computer is older than this app and cannot settle changes one at a time: keep yours or take the file’s"
    );
    it.act(DraftAct::Keep);
    assert_eq!(it.app.draft()?.said, None, "what it was about is over");
    Ok(())
}

/// Dies with words waiting in the chat written over, or left there with nothing said.
#[test]
fn the_question_for_yi_never_replaces_words_that_wait() -> Check {
    let mut it = Settles::new(false)?;
    let words = |it: &Settles| {
        let thread = it.app.0.wire.threads.get(&id().thread);
        thread.and_then(|thread| thread.prefill.clone())
    };
    let ask = |it: &mut Settles, full: bool| {
        it.act(DraftAct::Settle(SettleAct::Ask { full }));
        it.app.draft().map(|draft| draft.said.clone())
    };
    assert_eq!(ask(&mut it, true)?.as_deref(), Some(CHAT_FULL));
    assert_eq!(words(&it), None);
    ask(&mut it, false)?;
    let asked = words(&it).ok_or("nothing in the chat")?;
    assert!(asked.contains("fn mine()") && asked.contains("fn theirs()"));
    let thread = it.app.0.wire.threads.get_mut(&id().thread);
    thread.ok_or("no thread")?.prefill = Some("mine 日本".to_owned());
    assert_eq!(ask(&mut it, false)?.as_deref(), Some(CHAT_FULL));
    assert_eq!(words(&it).as_deref(), Some("mine 日本"));
    // A prompt that went back has its words on the way to the same box.
    let thread = it.app.0.wire.threads.get_mut(&id().thread);
    let thread = thread.ok_or("no thread")?;
    (thread.prefill, thread.unsent) = (None, Some("taken back".to_owned()));
    assert_eq!(ask(&mut it, false)?.as_deref(), Some(CHAT_FULL));
    assert_eq!(words(&it), None);
    Ok(())
}

fn merge(app: &mut App, ask: MergeAsk) -> Vec<Value> {
    let ask = DraftMsg::Merge(ThreadId::new("s"), ask);
    calls(&step(&mut app.0, Msg::Draft(ask)), "_yi/merge")
}

fn merges(app: &App) -> super::Merge {
    let merge = app.0.wire.merges.get(&ThreadId::new("s"));
    merge.cloned().unwrap_or_default()
}

fn told(app: &mut App, ask: &Value, key: &str, told: Value) -> Vec<Effect> {
    let mut line = json!({"jsonrpc": "2.0", "id": ask["id"]});
    line[key] = told;
    step(&mut app.0, Msg::Wire(WireEvent::Line(line.to_string())))
}

/// Dies with a merge the app gives up on while the host still writes files, one asked for twice,
/// one that cannot be stopped, or an older server's refusal said in its code.
#[test]
fn a_project_merge_is_the_hosts_and_has_no_clock() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = merge(&mut app, MergeAsk::Look);
    assert_eq!(ask[0]["params"], json!({"sessionId": "s", "dry": true}));
    let plan = json!({"branch": "yi/1", "base": "main", "home": "/p", "commits": 1, "files": 1});
    told(&mut app, &ask[0], "result", json!({"plan": plan}));
    let ask = merge(&mut app, MergeAsk::Go);
    assert_eq!(ask[0]["params"], json!({"sessionId": "s", "dry": false}));
    let at = Millis(10 * 60_000);
    step(&mut app.0, Msg::Wire(WireEvent::Poll { at }));
    assert_eq!(merges(&app).out, Some(MergeAsk::Go));
    assert_eq!(merges(&app).said, None);
    assert!(merge(&mut app, MergeAsk::Go).is_empty(), "two at once");
    let stop = merge(&mut app, MergeAsk::Stop);
    let params = json!({"sessionId": "s", "dry": true, "stop": true});
    assert_eq!(stop[0]["params"], params, "an older host only looks");
    told(&mut app, &stop[0], "result", json!({"plan": plan}));
    let said = merges(&app).said.unwrap_or_default();
    assert!(
        said.contains("cannot stop a merge. Still merging"),
        "{said}"
    );
    let why = "yi/1 was not merged. Nothing was changed.";
    let refresh = told(&mut app, &ask[0], "result", json!({"said": why}));
    assert_eq!(merges(&app).said.as_deref(), Some(why));
    let read = |effect: &Effect| matches!(effect, Effect::Source(_, SourceCmd::Refresh));
    assert!(refresh.iter().any(read), "Changes still shows what was");

    let older = json!({"code": -32601, "message": "unknown method"});
    let ask = merge(&mut app, MergeAsk::Go);
    told(&mut app, &ask[0], "error", older);
    let said = "Yi on this computer is older than this app: update it there to merge";
    assert_eq!(merges(&app).said.as_deref(), Some(said));

    merge(&mut app, MergeAsk::Go);
    let down = WireEvent::Down {
        at: Millis(700_000),
        why: Down::Closed("gone".to_owned()),
    };
    step(&mut app.0, Msg::Wire(down));
    let lost = merges(&app);
    assert!(lost.lost && lost.out.is_none() && lost.said.is_none());
    let mut app = App(Model::default());
    assert!(merge(&mut app, MergeAsk::Look).is_empty());
    let said = merges(&app).said.unwrap_or_default();
    assert_eq!(said, "Yi is not connected, so nothing was merged.");
    Ok(())
}

/// Dies with Merge and Bring shut for good since the worker that was asked is gone and answers
/// nothing, or with what came of them never looked at.
#[test]
fn a_replaced_worker_or_a_silent_one_leaves_no_merge_shut() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let thread = ThreadId::new("s");
    let bring = |ask| Msg::Draft(DraftMsg::Bring(ThreadId::new("s"), ask));
    let busy = |app: &App| app.0.wire.brings.get(&thread).is_some_and(Bring::busy);
    merge(&mut app, MergeAsk::Go);
    step(&mut app.0, bring(BringAsk::Finish));
    let swapped = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s",
        "update": {"sessionUpdate": "_yi/worker_replaced", "binary": "yi", "generation": 2}}});
    let next = step(&mut app.0, Msg::Wire(WireEvent::Line(swapped.to_string())));
    let looks = [calls(&next, "_yi/merge"), brings(&next)].concat();
    assert_eq!(looks.len(), 2, "each is looked at once: {looks:?}");
    assert_eq!(looks[0]["params"], json!({"sessionId": "s", "dry": true}));
    assert_eq!(looks[1]["params"]["do"], "look");
    let why = "A merge is already running in the project folder.";
    told(
        &mut app,
        &looks[0],
        "result",
        json!({"refused": why, "running": true}),
    );
    let stands = json!({"from": "main", "into": "yi/1", "active": true});
    told(&mut app, &looks[1], "result", stands.clone());
    let now = merges(&app);
    assert!(now.lost && now.out.is_none() && now.stands.is_some_and(|it| it.running));
    assert!(!busy(&app));

    let stop = merge(&mut app, MergeAsk::Stop);
    told(
        &mut app,
        &stop[0],
        "result",
        json!({"said": "Stopped. Nothing was changed."}),
    );
    let now = merges(&app);
    assert_eq!(now.said.as_deref(), Some("Stopped. Nothing was changed."));
    assert!(!now.lost && now.out.is_none());

    let finish = brings(&step(&mut app.0, bring(BringAsk::Finish)));
    let stop = brings(&step(&mut app.0, bring(BringAsk::Stop)));
    assert_eq!(
        stop[0]["params"]["do"], "stop",
        "sent while the finish is out"
    );
    told(&mut app, &stop[0], "result", stands.clone());
    told(&mut app, &finish[0], "result", stands);
    assert!(!busy(&app));

    step(&mut app.0, bring(BringAsk::Start));
    let poll = |app: &mut App, at| step(&mut app.0, Msg::Wire(WireEvent::Poll { at: Millis(at) }));
    assert!(brings(&poll(&mut app, 30_000)).is_empty() && busy(&app));
    let look = brings(&poll(&mut app, 40_000));
    assert_eq!(look[0]["params"]["do"], "look");
    assert!(brings(&poll(&mut app, 80_000)).is_empty(), "asked for good");
    assert!(!busy(&app));
    Ok(())
}

/// Dies with git's failure dropped since it came late, or with a Stop that by then is a question
/// about answers instead of the end of that git.
#[test]
fn a_finish_has_no_clock_and_its_late_words_are_heard() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let thread = ThreadId::new("s");
    let finish = DraftMsg::Bring(thread.clone(), BringAsk::Finish);
    let finish = brings(&step(&mut app.0, Msg::Draft(finish)));
    let at = Millis(10 * 60_000);
    let late = step(&mut app.0, Msg::Wire(WireEvent::Poll { at }));
    assert!(brings(&late).is_empty(), "looked at as if it were lost");
    let stands = |app: &App| app.0.wire.brings.get(&thread).cloned().ok_or("no merge");
    assert!(stands(&app)?.finishing(), "Stop is gone");
    let why = "git stopped part way. It left 3 files in /日本: a, b, c.";
    let answer = json!({"from": "main", "into": "yi/1", "active": true, "said": why});
    told(&mut app, &finish[0], "result", answer);
    let now = stands(&app)?;
    assert!(!now.busy() && now.said.as_deref() == Some(why), "{now:?}");
    Ok(())
}

fn brings(effects: &[Effect]) -> Vec<Value> {
    calls(effects, "_yi/bring")
}

fn calls(effects: &[Effect], method: &str) -> Vec<Value> {
    let lines = effects.iter().filter_map(|effect| match effect {
        Effect::Wire(request) => serde_json::from_str::<Value>(&request.line).ok(),
        _ => None,
    });
    lines.filter(|line| line["method"] == method).collect()
}

/// Dies with main brought in by a look, two asks out at once, a refusal said to nobody who
/// asked, or a file settled in the Code pane still counted as open in Changes.
#[test]
fn main_is_brought_in_only_when_asked() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let thread = ThreadId::new("s");
    let bring = |app: &mut App, ask: BringAsk| {
        let msg = DraftMsg::Bring(thread.clone(), ask);
        brings(&step(&mut app.0, Msg::Draft(msg)))
    };
    let say = |app: &mut App, ask: &[Value], result: Value| {
        let id = ask.first().map(|ask| ask["id"].clone());
        let line = json!({"jsonrpc": "2.0", "id": id, "result": result});
        let line = WireEvent::Line(line.to_string());
        brings(&step(&mut app.0, Msg::Wire(line)))
    };
    let look = bring(&mut app, BringAsk::Look);
    assert_eq!(look[0]["params"]["do"], "look");
    let why = "Commit them first.";
    let refused = json!({"from": "main", "into": "yi/1", "refused": why});
    say(&mut app, &look, refused.clone());
    let said = |app: &App| app.0.wire.brings.get(&thread).and_then(|b| b.said.clone());
    assert_eq!(said(&app), None, "a refusal nobody asked for");
    let start = bring(&mut app, BringAsk::Start);
    assert_eq!(start[0]["params"]["do"], "start");
    assert!(bring(&mut app, BringAsk::Look).is_empty(), "two at once");
    let next = say(&mut app, &start, refused);
    assert_eq!(said(&app).as_deref(), Some(why));
    assert_eq!(next[0]["params"]["do"], "look", "the one that waited");
    let files = json!([{"path": "a.rs", "left": 1}]);
    let begun = json!({"from": "main", "into": "yi/1", "active": true, "files": files});
    say(&mut app, &next, begun);
    let settle = DraftMsg::Act(id(), DraftAct::Settle(SettleAct::Open));
    let mut effects = step(&mut app.0, Msg::Draft(settle));
    effects.extend(step(&mut app.0, Msg::Draft(DraftMsg::Now(Millis(2_000)))));
    let asked = effects.iter().find_map(|effect| match effect {
        Effect::Wire(request) if request.line.contains("_yi/settle") => {
            serde_json::from_str::<Value>(&request.line).ok()
        }
        _ => None,
    });
    let settled = json!({"path": "a.rs", "hash": hash(b""), "whole":
        {"yours": {"bytes": 1}, "theirs": {"bytes": null}, "answer": "yours"}});
    let again = say(
        &mut app,
        &[asked.ok_or("the clashes were not asked for")?],
        settled,
    );
    assert_eq!(again[0]["params"]["do"], "look");
    let all = json!([{"path": "a.rs", "left": 0}]);
    let ready = json!({"from": "main", "into": "yi/1", "active": true, "files": all});
    say(&mut app, &again, ready);
    let finish = bring(&mut app, BringAsk::Finish);
    let done = "main is in this chat now, 1 file settled.";
    let next = say(
        &mut app,
        &finish,
        json!({"from": "main", "into": "yi/1", "said": done}),
    );
    assert_eq!(next[0]["params"]["do"], "look");
    let bring = app.0.wire.brings.get(&thread).ok_or("no merge")?;
    assert_eq!(bring.stands, None, "main is not offered again meanwhile");
    assert!(!bring.busy() && bring.said.as_deref() == Some(done));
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

/// Dies with the files and the search of every thread ever deleted held until the app quits, or
/// with words no server has lost with their thread.
#[test]
fn a_deleted_threads_files_go_with_it_but_never_words_no_server_has() -> Check {
    use crate::reduce::searches::{Query, SearchAct, SearchMsg};
    let listed = |app: &mut App, rows: Value| {
        let list = json!({"sessions": rows});
        app.0.wire.merge(&list, Some("/repo"));
        app.0.wire.merge(&list, Some("/repo"));
    };
    for typed in [false, true] {
        let mut app = opened()?;
        listed(&mut app, json!([{"sessionId": "s", "cwd": "/repo"}]));
        let want = SearchAct::Want(Query::default());
        let want = SearchMsg::Act(id().thread, want);
        step(&mut app.0, Msg::Search(want));
        if typed {
            app.act(2_000, DraftAct::Type("fn mine() {}\n".to_owned()))?;
        }
        listed(&mut app, json!([{"sessionId": "s", "cwd": "/repo"}]));
        assert!(app.draft().is_ok(), "the thread is still listed");
        // A folder the server could not find is answered with no rows, as an empty one is.
        listed(&mut app, json!([]));
        assert!(app.0.wire.gone.is_empty(), "no row says nothing is there");
        listed(&mut app, json!([{"sessionId": "s", "cwd": "/repo"}]));
        listed(&mut app, json!([{"sessionId": "other", "cwd": "/repo"}]));
        assert_eq!(app.draft().is_ok(), typed);
        assert!(app.0.wire.searches.get(&id().thread).is_none());
    }
    Ok(())
}

/// Dies with a living session's shells closed and its pictures deleted, because one list passed
/// over it: its file could not be read at that moment.
#[test]
fn one_list_without_a_thread_lets_go_of_nothing_but_two_in_a_row_do() -> Check {
    let mut app = opened()?;
    let mut lists = |names: &[&str]| {
        for name in names {
            let list = json!({"sessions": [{"sessionId": name, "cwd": "/repo"}]});
            app.0.wire.merge(&list, Some("/repo"));
        }
        (app.0.wire.gone.contains(&id().thread), app.draft().is_ok())
    };
    assert_eq!(lists(&["s", "other"]), (false, true));
    assert_eq!(lists(&["s", "other"]), (false, true), "counted across");
    assert_eq!(lists(&["other"]), (true, false));
    Ok(())
}
