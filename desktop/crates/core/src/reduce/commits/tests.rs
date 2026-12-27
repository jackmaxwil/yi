use serde_json::{Value, json};
use yi_types::commit::{COMMIT_CHANGED, COMMIT_METHOD, PUSH_METHOD};

use super::{CommitAct, LOOK, Uncommitted};
use crate::feed::{CHANGES, SourceCmd};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn std::error::Error>>;
type Sent = Vec<(Value, String, Value)>;

const RECORDED: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/commit-v1.jsonl");
const TOLD: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/commit-changed-v1.jsonl");

/// The answer the host gave to the recorded ask `id`.
fn recorded(id: &str) -> Result<Value, Box<dyn std::error::Error>> {
    for line in RECORDED.lines() {
        let line: Value = serde_json::from_str(line)?;
        if line["id"] == id && line.get("result").is_some() {
            return Ok(line["result"].clone());
        }
    }
    Err(format!("no recorded answer {id}").into())
}

struct App(Model);

impl App {
    /// A thread attached to a host, its uncommitted work as recorded on show.
    fn shown() -> Result<Self, Box<dyn std::error::Error>> {
        let mut app = App(Model::default());
        app.up(1)?;
        app.live()?;
        let ask = app.act(CommitAct::Look(Millis(10)))?;
        app.answer(&ask, recorded("changes")?)?;
        Ok(app)
    }

    fn up(&mut self, at: u64) -> Result<Sent, Box<dyn std::error::Error>> {
        let up = WireEvent::Up {
            at: Millis(at),
            server: "1".to_owned(),
            latency: None,
        };
        self.step(Msg::Wire(up))
    }

    fn live(&mut self) -> Check {
        let replay =
            json!({"sessionUpdate": "_yi/event", "seq": 0, "event": {"type": "agent_start"}});
        self.told(replay)?;
        let thread = self.0.wire.threads.get_mut(&id()).ok_or("no thread")?;
        thread.sync = crate::wire::replay::Sync::Live(None);
        Ok(())
    }

    fn told(&mut self, update: Value) -> Result<Sent, Box<dyn std::error::Error>> {
        self.line(json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s", "update": update}}))
    }

    fn line(&mut self, line: Value) -> Result<Sent, Box<dyn std::error::Error>> {
        self.step(Msg::Wire(WireEvent::Line(line.to_string())))
    }

    fn act(&mut self, act: CommitAct) -> Result<Sent, Box<dyn std::error::Error>> {
        self.step(Msg::Commit(id(), act))
    }

    fn step(&mut self, msg: Msg) -> Result<Sent, Box<dyn std::error::Error>> {
        let mut sent = Vec::new();
        for effect in step(&mut self.0, msg) {
            let Effect::Wire(request) = effect else {
                continue;
            };
            let line: Value = serde_json::from_str(&request.line)?;
            let method = line["method"].as_str().unwrap_or_default().to_owned();
            if method.starts_with("_yi/c") || method == PUSH_METHOD || method == "_yi/revert_hunk" {
                sent.push((line["id"].clone(), method, line["params"].clone()));
            }
        }
        Ok(sent)
    }

    fn answer(&mut self, ask: &Sent, result: Value) -> Result<Sent, Box<dyn std::error::Error>> {
        let id = ask.first().ok_or("nothing was asked")?.0.clone();
        self.line(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn commit(&self) -> Result<&Uncommitted, Box<dyn std::error::Error>> {
        Ok(self.0.wire.commits.get(&id()).ok_or("nothing is kept")?)
    }
}

fn id() -> ThreadId {
    ThreadId::new("s")
}

/// The recorded file's path and its two pieces.
fn pieces(app: &App) -> Result<(String, String, String), Box<dyn std::error::Error>> {
    let file = app.commit()?.files().first().ok_or("no file")?;
    let [first, second] = &file.hunks[..] else {
        return Err("the recording has two pieces".into());
    };
    Ok((file.path.clone(), first.clone(), second.clone()))
}

/// Dies with an unticked piece sent for a commit, or the words of the next message lost to the
/// answer of the last.
#[test]
fn the_ticked_piece_and_the_message_are_what_is_sent() -> Check {
    let mut app = App::shown()?;
    let (path, first, second) = pieces(&app)?;
    app.act(CommitAct::Tick(path.clone(), Some(first)))?;
    app.act(CommitAct::Write("Add a line\n\nIt is 日本.".to_owned()))?;
    let ask = app.act(CommitAct::Commit { push: false })?;
    let (_, method, params) = ask.first().ok_or("nothing was sent")?;
    assert_eq!(method, COMMIT_METHOD);
    assert_eq!(params["message"], "Add a line\n\nIt is 日本.");
    assert_eq!(params["pieces"][0]["path"], path);
    assert_eq!(params["pieces"][0]["hunks"], json!([second]));
    assert_eq!(params["pieces"].as_array().map(Vec::len), Some(1));
    assert_eq!(params["branch"], recorded("changes")?["branch"]);
    assert!(app.act(CommitAct::Commit { push: false })?.is_empty());
    app.act(CommitAct::Write("The next one".to_owned()))?;
    app.answer(&ask, recorded("commit")?)?;
    let commit = app.commit()?;
    assert_eq!(commit.message, "The next one");
    assert_eq!(commit.said, Some((true, "Committed b534cf93.".to_owned())));
    assert_eq!(commit.run, None);
    Ok(())
}

/// Dies with a main branch pushed on one press, or the push sent before its commit is made.
#[test]
fn a_push_to_the_main_branch_waits_for_its_name() -> Check {
    let mut app = App::shown()?;
    let mut main = recorded("changes")?;
    main["id"] = json!("moved");
    main["push"] = json!({"remote": "origin", "branch": "main", "main": true, "ahead": 1});
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 10)))?;
    app.answer(&look, main)?;
    app.act(CommitAct::Write("Add a line".to_owned()))?;
    assert!(app.act(CommitAct::Commit { push: true })?.is_empty());
    assert_eq!(app.commit()?.confirm.as_deref(), Some("main"));
    assert!(app.act(CommitAct::Confirm(false))?.is_empty());
    app.act(CommitAct::Commit { push: true })?;
    let ask = app.act(CommitAct::Confirm(true))?;
    assert_eq!(ask.first().map(|ask| ask.1.as_str()), Some(COMMIT_METHOD));
    let push = app.answer(&ask, recorded("commit")?)?;
    let (_, method, params) = push.first().ok_or("no push followed")?;
    assert_eq!(
        (method.as_str(), &params["confirm"]),
        (PUSH_METHOD, &json!("main"))
    );
    assert_eq!(params["branch"], recorded("changes")?["branch"]);
    app.answer(&push, json!({"pushed": "origin/main"}))?;
    let said = Some((true, "Pushed to origin/main.".to_owned()));
    assert_eq!(app.commit()?.said, said);
    Ok(())
}

/// Dies with what a person left out taken by the next commit, or keeping the made one from being
/// pushed, or a yes to the main branch committing what is left in place of pushing.
#[test]
fn what_was_left_out_stays_out_and_holds_no_push_back() -> Check {
    let mut app = App::shown()?;
    let (path, first, second) = pieces(&app)?;
    app.act(CommitAct::Tick(path.clone(), Some(first.clone())))?;
    app.act(CommitAct::Write("Add a line".to_owned()))?;
    let mut goes = recorded("changes")?;
    goes["id"] = json!("goes");
    goes["push"] = json!({"remote": "origin", "branch": "work", "ahead": 0});
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 10)))?;
    app.answer(&look, goes)?;
    let ask = app.act(CommitAct::Commit { push: true })?;
    let push = app.answer(&ask, recorded("commit")?)?;
    app.answer(&push, json!({"confirm": "work"}))?;
    let push = app.act(CommitAct::Confirm(true))?;
    let (_, method, params) = push.first().ok_or("nothing was sent")?;
    assert_eq!(
        (method.as_str(), &params["confirm"]),
        (PUSH_METHOD, &json!("work"))
    );
    app.answer(&push, json!({"refused": "The remote has newer work."}))?;

    let mut left = recorded("changes")?;
    left["id"] = json!("left");
    left["push"] = json!({"remote": "origin", "branch": "work", "ahead": 1});
    if let Some(hunks) = left["files"][0]["hunks"].as_array_mut() {
        hunks.retain(|id| *id != json!(second));
    }
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 20)))?;
    app.answer(&look, left)?;
    let commit = app.commit()?;
    assert!(!commit.picks.has(&commit.files()[0], &first));
    assert_eq!(commit.tally().picked, 0);
    let push = app.act(CommitAct::Commit { push: true })?;
    assert_eq!(push.first().map(|ask| ask.1.as_str()), Some(PUSH_METHOD));

    let mut clean = recorded("changes")?;
    (clean["id"], clean["files"]) = (json!("clean"), json!([]));
    let look = app.act(CommitAct::Look(Millis(2 * LOOK.0 + 20)))?;
    app.answer(&look, clean)?;
    let look = app.act(CommitAct::Look(Millis(3 * LOOK.0 + 30)))?;
    app.answer(&look, recorded("changes")?)?;
    let commit = app.commit()?;
    assert!(
        commit.picks.has(&commit.files()[0], &first),
        "an old tick outlived a clean folder"
    );
    Ok(())
}

/// Dies with a slow hook given up on after the deadline every other ask has, its output not
/// shown, or a refusal that takes the person's message with it.
#[test]
fn a_running_hook_is_waited_for_and_a_refusal_keeps_the_message() -> Check {
    let mut app = App::shown()?;
    app.act(CommitAct::Write("Add a line".to_owned()))?;
    let ask = app.act(CommitAct::Commit { push: false })?;
    let mut told = TOLD.lines().map(serde_json::from_str::<Value>);
    app.told(told.next().ok_or("no notice")??)?;
    for at in [40_000, 80_000] {
        app.step(Msg::Wire(WireEvent::Poll { at: Millis(at) }))?;
    }
    let run = app
        .commit()?
        .run
        .clone()
        .ok_or("the hook was given up on")?;
    assert_eq!(run.output, "checking 日本\n");
    let stop = app.act(CommitAct::Stop)?;
    assert_eq!(
        stop.first().map(|ask| ask.1.as_str()),
        Some("_yi/commit_stop")
    );
    app.told(told.next().ok_or("no end")??)?;
    assert!(
        app.commit()?.run.is_some(),
        "the notice came before the answer"
    );
    app.answer(&ask, recorded("stopped")?)?;
    let commit = app.commit()?;
    let said = Some((false, "Stopped. Nothing was committed.".to_owned()));
    assert_eq!((&commit.said, commit.run.is_none()), (&said, true));
    assert_eq!(
        (commit.message.as_str(), commit.output.as_str()),
        ("Add a line", "checking 日本\n")
    );
    Ok(())
}

/// Dies with a commit made in another app not shown as running here.
#[test]
fn another_apps_commit_shows_while_it_runs() -> Check {
    let mut app = App::shown()?;
    for (line, running) in TOLD.lines().zip([true, false]) {
        let told: Value = serde_json::from_str(line)?;
        assert_eq!(told["sessionUpdate"], COMMIT_CHANGED);
        app.told(told)?;
        assert_eq!(app.commit()?.run.is_some(), running);
    }
    let look = app.act(CommitAct::Look(Millis(20)))?;
    assert_eq!(look.len(), 1, "the folder is looked at again at once");
    Ok(())
}

/// Dies with a draft written over the words typed while it was made, or one never marked as Yi's.
#[test]
fn a_draft_never_goes_over_typed_words() -> Check {
    let mut app = App::shown()?;
    let ask = app.act(CommitAct::Draft)?;
    assert!(app.commit()?.drafting());
    app.answer(&ask, json!({"text": "Limit 日本\n\nWhy."}))?;
    let commit = app.commit()?;
    assert!(commit.drafted() && commit.message == "Limit 日本\n\nWhy.");
    let ask = app.act(CommitAct::Draft)?;
    app.act(CommitAct::Write("Mine".to_owned()))?;
    assert!(!app.commit()?.drafted());
    app.answer(&ask, json!({"text": "Another"}))?;
    assert_eq!(app.commit()?.message, "Mine");
    assert_eq!(app.act(CommitAct::Draft)?, []);
    let kept = "The message is yours: clear it, and Yi drafts one.";
    let commit = app.commit()?;
    assert_eq!(commit.said, Some((false, kept.to_owned())));
    assert_eq!(
        (commit.message.as_str(), commit.drafting()),
        ("Mine", false)
    );
    app.act(CommitAct::Write(" \n".to_owned()))?;
    let ask = app.act(CommitAct::Draft)?;
    app.answer(&ask, json!({"text": null, "reason": "no model"}))?;
    let said = Some((false, "No draft: no model".to_owned()));
    assert_eq!(app.commit()?.said, said);
    Ok(())
}

/// Dies when a draft that comes after the commit talks over how the commit went.
#[test]
fn a_late_draft_says_nothing_over_a_commit() -> Check {
    for first in [true, false] {
        let mut app = App::shown()?;
        let draft = app.act(CommitAct::Draft)?;
        app.act(CommitAct::Write("Mine".to_owned()))?;
        let ask = app.act(CommitAct::Commit { push: false })?;
        if first {
            app.answer(&draft, json!({"text": "Another"}))?;
        }
        app.answer(&ask, recorded("commit")?)?;
        if !first {
            app.answer(&draft, json!({"text": "Another"}))?;
        }
        let commit = app.commit()?;
        let said = Some((true, "Committed b534cf93.".to_owned()));
        assert_eq!((&commit.said, commit.message.as_str()), (&said, ""));
    }
    Ok(())
}

/// Dies when an earlier draft's late answer is taken for the one asked for since a commit.
#[test]
fn a_late_draft_is_not_the_next_ones() -> Check {
    let mut app = App::shown()?;
    let late = app.act(CommitAct::Draft)?;
    app.act(CommitAct::Write("Mine".to_owned()))?;
    let ask = app.act(CommitAct::Commit { push: false })?;
    app.answer(&ask, recorded("commit")?)?;
    let next = app.act(CommitAct::Draft)?;
    app.answer(&late, json!({"text": "Größe"}))?;
    let commit = app.commit()?;
    assert_eq!((commit.drafting(), commit.message.as_str()), (true, ""));
    app.answer(&next, json!({"text": "日本"}))?;
    assert_eq!(app.commit()?.message, "日本");
    Ok(())
}

/// Dies when a yes to one branch pushes another, the folder having moved while the question stood,
/// or when a look that only now names the branch the host asked by takes the question away.
#[test]
fn a_question_goes_with_the_branch_it_named() -> Check {
    let goes = |branch: &str, main: bool| {
        let mut answer = recorded("changes")?;
        answer["id"] = json!(branch);
        answer["push"] = json!({"remote": "origin", "branch": branch, "main": main, "ahead": 1});
        Ok::<Value, Box<dyn std::error::Error>>(answer)
    };
    let mut app = App::shown()?;
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 10)))?;
    app.answer(&look, goes("main", true)?)?;
    app.act(CommitAct::Write("Größe".to_owned()))?;
    assert_eq!(app.act(CommitAct::Commit { push: true })?, []);
    let refused = json!({"id": "", "refused": "A merge is on its way.", "files": []});
    for (n, answer) in [(2, refused.clone()), (3, goes("main", true)?), (4, refused)] {
        let look = app.act(CommitAct::Look(Millis(n * LOOK.0 + 10)))?;
        app.answer(&look, answer)?;
        let commit = app.commit()?;
        assert_eq!(
            (commit.confirm.as_deref(), &commit.said),
            (Some("main"), &None)
        );
    }
    let look = app.act(CommitAct::Look(Millis(5 * LOOK.0 + 10)))?;
    app.answer(&look, goes("wörk", false)?)?;
    let moved = "A push goes somewhere else now, so nothing was pushed.";
    let commit = app.commit()?;
    assert_eq!(commit.confirm, None);
    assert_eq!(commit.said, Some((false, moved.to_owned())));
    assert_eq!(app.act(CommitAct::Confirm(true))?, []);

    let ask = app.act(CommitAct::Commit { push: true })?;
    let push = app.answer(&ask, recorded("commit")?)?;
    app.answer(&push, json!({"confirm": "main"}))?;
    let look = app.act(CommitAct::Look(Millis(6 * LOOK.0 + 10)))?;
    app.answer(&look, goes("main", true)?)?;
    let push = app.act(CommitAct::Confirm(true))?;
    let sent = push.first().map(|ask| (ask.1.as_str(), &ask.2["confirm"]));
    assert_eq!(sent, Some((PUSH_METHOD, &json!("main"))));
    Ok(())
}

/// Dies when a look the host refused ticks again what a person had left out.
#[test]
fn a_refused_look_leaves_the_ticks() -> Check {
    let mut app = App::shown()?;
    let (path, first, _) = pieces(&app)?;
    app.act(CommitAct::Tick(path, Some(first.clone())))?;
    let refused = json!({"id": "", "refused": "A merge is on its way.", "files": []});
    for (n, answer) in [(1, refused), (2, recorded("changes")?)] {
        let look = app.act(CommitAct::Look(Millis(n * LOOK.0 + 10)))?;
        app.answer(&look, answer)?;
    }
    let commit = app.commit()?;
    assert_eq!(commit.tally().picked, 1);
    assert!(!commit.picks.has(&commit.files()[0], &first));
    Ok(())
}

/// Dies with an unchanged folder's list dropped, the host asked more often than [`LOOK`], or an
/// older host asked for ever.
#[test]
fn looking_is_rested_and_an_older_host_is_asked_once() -> Check {
    let mut app = App::shown()?;
    assert!(app.act(CommitAct::Look(Millis(LOOK.0 + 9)))?.is_empty());
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 10)))?;
    let seen = look.first().map(|ask| ask.2["seen"].clone());
    assert_eq!(seen, Some(recorded("changes")?["id"].clone()));
    app.answer(&look, recorded("same")?)?;
    assert_eq!(app.commit()?.files().len(), 1);
    let look = app.act(CommitAct::Look(Millis(LOOK.0 * 3)))?;
    let id = look.first().ok_or("no ask")?.0.clone();
    app.line(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no"}}))?;
    assert!(app.commit()?.older);
    assert!(app.act(CommitAct::Look(Millis(LOOK.0 * 9)))?.is_empty());
    app.step(Msg::Wire(WireEvent::Down {
        why: Down::Stopped,
        at: Millis(90_000),
    }))?;
    app.up(90_001)?;
    app.live()?;
    let look = app.act(CommitAct::Look(Millis(90_002)))?;
    assert_eq!(look.len(), 1, "the host may have been updated meanwhile");
    Ok(())
}

/// Dies when what a commit left for the person to do is gone as soon as its push is over.
#[test]
fn what_a_commit_left_to_do_outlives_its_push() -> Check {
    let mut app = App::shown()?;
    let mut goes = recorded("changes")?;
    goes["id"] = json!("goes");
    goes["push"] = json!({"remote": "origin", "branch": "work", "ahead": 0});
    let look = app.act(CommitAct::Look(Millis(LOOK.0 + 10)))?;
    app.answer(&look, goes)?;
    app.act(CommitAct::Write("Add a line".to_owned()))?;
    let ask = app.act(CommitAct::Commit { push: true })?;
    let made = json!({"sha": "b534cf93aa", "note": "Run `git reset -- 日本` first."});
    let push = app.answer(&ask, made)?;
    app.answer(&push, json!({"pushed": "origin/work"}))?;
    let said = "Committed b534cf93. Run `git reset -- 日本` first. Pushed to origin/work.";
    assert_eq!(app.commit()?.said, Some((false, said.to_owned())));
    Ok(())
}

/// Dies with the branch's own files and commits left as they were once the work moves: a phone
/// reads them only when told to. Or with them read again at every look, though nothing moved.
#[test]
fn the_branch_is_read_again_once_the_work_moves_and_only_then() -> Check {
    let mut app = App::shown()?;
    let shown = recorded("changes")?;
    let same = json!({"id": shown["id"], "same": true, "files": []});
    let mut moved = shown.clone();
    moved["id"] = json!("moved é");
    let looks = [
        (&shown, false),
        (&same, false),
        (&moved, true),
        (&moved, false),
        (&shown, true),
    ];
    for (n, (told, read)) in looks.into_iter().enumerate() {
        let ask = app.act(CommitAct::Look(Millis(20 + (n as u64 + 1) * LOOK.0)))?;
        let id = ask.first().ok_or("nothing was asked")?.0.clone();
        let line = json!({"jsonrpc": "2.0", "id": id, "result": told}).to_string();
        let effects = step(&mut app.0, Msg::Wire(WireEvent::Line(line)));
        let refresh = Effect::Source(CHANGES, SourceCmd::Refresh);
        assert_eq!(effects.contains(&refresh), read, "look {n}");
    }
    Ok(())
}
