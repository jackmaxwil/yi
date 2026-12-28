use serde_json::{Value, json};
use yi_types::testing::{AcpTestsChanged, TESTS_METHOD};

use super::stand_in::Host;
use super::{Bench, TestFile, TestState, TestsAct, TestsAsk, TestsOf};
use crate::ids::{Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::{Down, WireEvent};

type Check = Result<(), Box<dyn std::error::Error>>;

fn thread() -> ThreadId {
    ThreadId::new("s")
}

fn asks(effects: &[Effect]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let mut asks = Vec::new();
    for effect in effects {
        if let Effect::Wire(request) = effect {
            let line: Value = serde_json::from_str(&request.line)?;
            if line["method"] == TESTS_METHOD {
                asks.push(line);
            }
        }
    }
    Ok(asks)
}

struct App(Model);

impl App {
    fn step(&mut self, msg: Msg) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        asks(&step(&mut self.0, msg))
    }

    fn up(&mut self, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        self.step(Msg::Wire(WireEvent::Up {
            at: Millis(at),
            server: "1".to_owned(),
            latency: None,
        }))
    }

    fn act(&mut self, act: TestsAct) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        self.step(Msg::Tests(thread(), act))
    }

    fn line(&mut self, line: &Value) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        self.step(Msg::Wire(WireEvent::Line(line.to_string())))
    }

    fn bench(&self) -> Result<&Bench, Box<dyn std::error::Error>> {
        Ok(self.0.wire.benches.get(&thread()).ok_or("no tests")?)
    }
}

fn list() -> AcpTestsChanged {
    let test = |name: &str, line| yi_types::testing::Test {
        name: name.to_owned(),
        line,
        ..yi_types::testing::Test::default()
    };
    AcpTestsChanged {
        files: vec![TestFile {
            path: "src/été.rs".to_owned(),
            tests: vec![test("adds", 3), test("subtracts", 9)],
            ..TestFile::default()
        }],
        ..AcpTestsChanged::default()
    }
}

/// Dies with the list asked for on every draw, a press sent before the person made it, or a result
/// the server tells of not put on its test.
#[test]
fn a_list_is_asked_for_once_and_a_press_runs() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let mut host = Host::on(thread(), list());
    let first = step(&mut app.0, Msg::Tests(thread(), TestsAct::Want));
    host.answer(&mut app.0, first);
    assert!(app.act(TestsAct::Want)?.is_empty(), "asked twice");
    assert_eq!(host.asked, [TestsAsk::Open]);
    assert_eq!(app.bench()?.headline(), "2 tests in 1 file");
    let run = TestsAct::Press(TestsAsk::Run(TestsOf::All));
    let run = step(&mut app.0, Msg::Tests(thread(), run));
    host.answer(&mut app.0, run);
    assert_eq!(host.asked.last(), Some(&TestsAsk::Run(TestsOf::All)));
    assert!(app.bench()?.going());
    let mut failed = list();
    if let Some(test) = failed.files.first_mut().and_then(|file| file.tests.pop()) {
        let test = yi_types::testing::Test {
            state: TestState::Failed,
            run: 1,
            ..test
        };
        failed
            .files
            .iter_mut()
            .for_each(|file| file.tests = vec![test.clone()]);
    }
    host.tell(&mut app.0, failed);
    let states: Vec<_> = (app.bench()?.files().iter().flat_map(|file| &file.tests))
        .map(|test| (test.name.as_str(), test.state.clone()))
        .collect();
    let wanted = [("adds", TestState::Idle), ("subtracts", TestState::Failed)];
    assert_eq!(states, wanted);
    Ok(())
}

/// Dies with a run that takes longer than an ask may answered with "no answer", or the late answer
/// thrown away.
#[test]
fn an_answer_that_comes_late_is_taken() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = app.act(TestsAct::Want)?;
    let id = ask.first().ok_or("no ask")?["id"].clone();
    app.step(Msg::Wire(WireEvent::Poll {
        at: Millis(3_600_000),
    }))?;
    assert_eq!(app.bench()?.said(), None);
    let mut whole = list();
    (whole.rev, whole.full) = (1, true);
    app.line(&json!({"jsonrpc": "2.0", "id": id, "result": whole}))?;
    assert_eq!(app.bench()?.total(), 2);
    Ok(())
}

/// Dies with a run pressed while the connection is down begun once it is back, or the list not
/// asked for again then.
#[test]
fn a_press_with_no_connection_starts_nothing_later() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    app.act(TestsAct::Want)?;
    app.step(Msg::Wire(WireEvent::Down {
        at: Millis(2_000),
        why: Down::NoServer,
    }))?;
    let run = TestsAct::Press(TestsAsk::Run(TestsOf::All));
    assert!(app.act(run)?.is_empty());
    let said = app.bench()?.said();
    assert_eq!(said, Some("Not connected, so nothing was run."));
    let again = app.up(3_000)?;
    let doing: Vec<&Value> = again.iter().map(|ask| &ask["params"]["do"]).collect();
    assert_eq!(doing, ["open"]);
    Ok(())
}

/// Dies with a server too old for the verb said as a failure of the tests, or asked in a loop.
#[test]
fn an_older_server_is_named_and_left_alone() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = app.act(TestsAct::Want)?;
    let id = ask.first().ok_or("no ask")?["id"].clone();
    let error = json!({"code": -32601, "message": "method not found"});
    let next = app.line(&json!({"jsonrpc": "2.0", "id": id, "error": error}))?;
    assert!(next.is_empty(), "{next:?}");
    let said = app.bench()?.said().unwrap_or_default();
    assert!(said.contains("too old to run tests"), "{said}");
    Ok(())
}

/// Dies with a server that is changing workers asked again at once, or never again.
#[test]
fn a_busy_server_is_asked_again_after_a_rest() -> Check {
    let mut app = App(Model::default());
    app.up(1_000)?;
    let ask = app.act(TestsAct::Want)?;
    let id = ask.first().ok_or("no ask")?["id"].clone();
    let error = json!({"code": -32000, "message": "busy"});
    let next = app.line(&json!({"jsonrpc": "2.0", "id": id, "error": error}))?;
    assert!(next.is_empty(), "{next:?}");
    let mut asked = Vec::new();
    for at in [1_500, 10_000] {
        asked.push(
            app.step(Msg::Wire(WireEvent::Poll { at: Millis(at) }))?
                .len(),
        );
    }
    assert_eq!(asked, [0, 1]);
    Ok(())
}
