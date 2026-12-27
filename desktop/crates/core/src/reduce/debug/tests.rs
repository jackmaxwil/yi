use std::error::Error;

use serde_json::Value;
use yi_types::debug::{AcpDebugChanged, DEBUG_METHOD, DebugAsk, DebugLine, DebugState};

use super::stand_in::{answer, asks, read, told};
use super::{DebugHeld, DebugStatus};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn Error>>;

/// What the terminal app really asked a server, and what that server answered.
const RECORDED: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/debug-v1.jsonl");
const TOLD: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/debug-changed-v1.jsonl");

struct App(Model, ThreadId);

impl App {
    fn new() -> App {
        App(Model::default(), ThreadId::new("s"))
    }

    fn up() -> App {
        let mut app = App::new();
        app.link();
        app
    }

    fn link(&mut self) -> Vec<Effect> {
        let up = WireEvent::Up {
            at: Millis(0),
            server: "1".to_owned(),
            latency: None,
        };
        step(&mut self.0, Msg::Wire(up))
    }

    fn ask(&mut self, ask: DebugAsk) -> Vec<Effect> {
        step(&mut self.0, Msg::Debug(self.1.clone(), Box::new(ask)))
    }

    fn poll(&mut self, at: u64) -> Vec<Effect> {
        let at = Millis(at);
        step(&mut self.0, Msg::Wire(WireEvent::Poll { at }))
    }

    fn held(&self) -> Result<&DebugHeld, String> {
        let held = self.0.wire.debugs.get(&self.1);
        held.ok_or_else(|| "no debugger is known".to_owned())
    }
}

#[test]
fn each_recorded_ask_leaves_the_app_as_the_server_took_it_and_its_answer_shows() -> Check {
    let mut app = App::up();
    let (mut sent, mut seen) = (Vec::new(), 0);
    for line in RECORDED.lines().filter(|line| !line.is_empty()) {
        let mut line: Value = serde_json::from_str(line)?;
        if line["method"] == DEBUG_METHOD {
            app.1 = ThreadId::new(line["params"]["sessionId"].as_str().ok_or("no session")?);
            let ask: DebugAsk = serde_json::from_value(line["params"].clone())?;
            sent = app.ask(ask);
            let Some(Effect::Wire(request)) = sent.first() else {
                // The app asks how a debugger stands once: the server tells of every change.
                assert_eq!(line["params"]["do"], "look", "nothing was sent for {line}");
                continue;
            };
            let request: Value = serde_json::from_str(&request.line)?;
            assert_eq!(request["params"], line["params"]);
            continue;
        }
        let Some(result) = line.get_mut("result").map(Value::take) else {
            continue;
        };
        let result: AcpDebugChanged = serde_json::from_value(result)?;
        answer(&mut app.0, &sent, Ok(&result));
        let state = result.state.ok_or("an answer with no state")?;
        if !sent.is_empty() {
            assert_eq!(app.held()?.view.state, *state);
            assert_eq!(app.held()?.refused, None);
            seen += 1;
        }
    }
    assert!(seen > 20, "{seen} answers were read");
    Ok(())
}

#[test]
fn a_change_another_app_made_shows_and_an_older_answer_does_not_undo_it() -> Check {
    let mut app = App::up();
    let stepped = app.ask(DebugAsk::Over);
    let id = app.1.clone();
    for line in TOLD.lines().filter(|line| !line.is_empty()) {
        told(&mut app.0, &id, &read(line));
    }
    let shown = app.held()?.view.state.clone();
    assert_eq!(shown.status, DebugStatus::Building, "rev 29 is the newest");
    let old = AcpDebugChanged {
        state: Some(Box::new(DebugState {
            rev: shown.rev - 1,
            status: DebugStatus::Paused,
            ..shown.clone()
        })),
        lines: vec![DebugLine {
            n: 2,
            text: "é late".to_owned(),
            ..DebugLine::default()
        }],
        ..AcpDebugChanged::default()
    };
    answer(&mut app.0, &stepped, Ok(&old));
    assert_eq!(app.held()?.view.state, shown);
    let last = app.held()?.view.lines().next_back();
    assert_eq!(last.map(|line| line.text.as_str()), Some("é late"));
    Ok(())
}

#[test]
fn an_older_yi_is_named_in_words_that_say_what_to_do() -> Check {
    let mut app = App::up();
    let look = app.ask(DebugAsk::Look);
    answer(&mut app.0, &look, Err(-32601));
    let held = app.held()?;
    assert!(held.older);
    assert_eq!(
        held.refused.as_deref(),
        Some("Yi on this computer is older than this app: update it there to debug")
    );
    // The same app, after that Yi was updated.
    let again = app.ask(DebugAsk::Pause);
    answer(
        &mut app.0,
        &again,
        Ok(&read(r#"{"state":{"began":1,"rev":1,"status":"idle"}}"#)),
    );
    assert_eq!(
        (app.held()?.older, app.held()?.refused.as_deref()),
        (false, None)
    );
    Ok(())
}

#[test]
fn how_it_stands_is_asked_once_and_again_only_when_that_was_lost() -> Check {
    let mut app = App::new();
    assert!(
        asks(&app.ask(DebugAsk::Look)).is_empty(),
        "not connected yet"
    );
    assert_eq!(
        asks(&app.link()),
        [DebugAsk::Look],
        "it comes with the link"
    );
    assert!(
        asks(&app.ask(DebugAsk::Look)).is_empty(),
        "one is under way"
    );

    let down = WireEvent::Down {
        at: Millis(1),
        why: Down::Closed("gone".to_owned()),
    };
    step(&mut app.0, Msg::Wire(down));
    let again = app.link();
    assert_eq!(asks(&again), [DebugAsk::Look], "the server came back");
    // A worker being swapped answers that it is busy.
    answer(&mut app.0, &again, Err(-32000));
    let polled = app.poll(5_000);
    assert_eq!(asks(&polled), [DebugAsk::Look]);
    assert!(!app.0.wire.debugs.unknown(&app.1));
    Ok(())
}

/// Dies with a pane that waits for ever on a look that was refused or never answered, or that
/// throws away the answer a slow server did send.
#[test]
fn a_look_with_no_answer_is_asked_again_and_a_late_answer_is_taken() -> Check {
    let mut app = App::up();
    let first = app.ask(DebugAsk::Look);
    assert_eq!(asks(&app.poll(2_999)), [], "it has had no time");
    assert_eq!(asks(&app.poll(3_000)), [DebugAsk::Look]);
    let why = Some("Yi did not answer; asking again");
    assert_eq!(app.held()?.refused.as_deref(), why);
    // Any refusal but an older server's may pass.
    let again = app.poll(60_000);
    assert_eq!(asks(&again), [DebugAsk::Look]);
    answer(&mut app.0, &again, Err(-32_603));
    assert_eq!(asks(&app.poll(63_000)), [DebugAsk::Look]);

    let stands = read(r#"{"state":{"began":1,"rev":1,"status":"paused"}}"#);
    answer(&mut app.0, &first, Ok(&stands));
    assert_eq!(app.held()?.view.state.status, DebugStatus::Paused);
    assert_eq!(app.held()?.refused, None);
    assert_eq!(asks(&app.poll(90_000)), [], "it is known");
    Ok(())
}

/// Dies with what a person asked lost in silence when the link drops or the server restarts, or
/// the words gone as soon as the app asks how things stand.
#[test]
fn what_a_lost_ask_came_to_is_said_until_the_next_is_answered() -> Check {
    let mut app = App::up();
    let stands = read(r#"{"state":{"began":1,"rev":1,"status":"idle"}}"#);
    let first = app.ask(DebugAsk::Look);
    answer(&mut app.0, &first, Ok(&stands));
    app.ask(DebugAsk::Over);
    let down = WireEvent::Down {
        at: Millis(1),
        why: Down::Closed("gone".to_owned()),
    };
    step(&mut app.0, Msg::Wire(down));
    let unsure = Some(yi_types::debug::UNSURE);
    assert_eq!(app.held()?.refused.as_deref(), unsure);
    let again = app.link();
    assert_eq!(asks(&again), [DebugAsk::Look]);
    answer(&mut app.0, &again, Ok(&stands));
    assert_eq!(app.held()?.refused.as_deref(), unsure);
    let next = app.ask(DebugAsk::Over);
    answer(&mut app.0, &next, Err(-32000));
    let restarting = Some(yi_types::search::RESTARTING);
    assert_eq!(app.held()?.refused.as_deref(), restarting);
    let next = app.ask(DebugAsk::Over);
    answer(&mut app.0, &next, Ok(&stands));
    assert_eq!(app.held()?.refused, None);
    Ok(())
}
