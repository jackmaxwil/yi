//! A server's side of one folder's tests, with no server: a scene and a test answer the app's
//! real asks with it, so what they show is the reducer's own state.

use serde_json::{Value, json};
use yi_types::testing::{
    AcpTestsChanged, RunState, TESTS_CHANGED, TESTS_METHOD, TestRun, TestsAsk, TestsParams,
};

use crate::ids::ThreadId;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

/// The list the server holds for `thread`, and every ask it was sent.
#[derive(Debug, Clone)]
pub struct Host {
    thread: ThreadId,
    pub list: AcpTestsChanged,
    pub asked: Vec<TestsAsk>,
}

impl Host {
    pub fn on(thread: ThreadId, list: AcpTestsChanged) -> Host {
        Host {
            thread,
            list: AcpTestsChanged {
                rev: 1,
                full: true,
                ..list
            },
            asked: Vec::new(),
        }
    }

    /// Answers every tests ask among `effects`, and what those answers ask for.
    pub fn answer(&mut self, model: &mut Model, mut effects: Vec<Effect>) {
        while let Some(effect) = effects.pop() {
            let Effect::Wire(request) = effect else {
                continue;
            };
            let Ok(asked) = serde_json::from_str::<Value>(&request.line) else {
                continue;
            };
            if asked["method"] != TESTS_METHOD {
                continue;
            }
            let Ok(params) = serde_json::from_value::<TestsParams>(asked["params"].clone()) else {
                continue;
            };
            self.asked.push(params.ask.clone());
            let list = match params.ask {
                TestsAsk::Open => self.list.clone(),
                _ => AcpTestsChanged::default(),
            };
            let line = json!({"jsonrpc": "2.0", "id": asked["id"], "result": list});
            effects.extend(line_in(model, &line));
            if matches!(params.ask, TestsAsk::Run(_)) {
                self.runs(model, RunState::Running);
            }
        }
    }

    /// A run of every test stands at `state`, and the server says so.
    pub fn runs(&mut self, model: &mut Model, state: RunState) {
        let run = TestRun {
            id: 1,
            what: "all tests".to_owned(),
            state,
            ..self.list.run.clone().unwrap_or_default()
        };
        self.tell(
            model,
            AcpTestsChanged {
                run: Some(run),
                ..AcpTestsChanged::default()
            },
        );
    }

    /// The server says that `moved` moved.
    pub fn tell(&mut self, model: &mut Model, moved: AcpTestsChanged) {
        self.list.rev = self.list.rev.saturating_add(1);
        if moved.run.is_some() {
            self.list.run.clone_from(&moved.run);
        }
        let mut update = json!(AcpTestsChanged {
            rev: self.list.rev,
            ..moved
        });
        update["sessionUpdate"] = json!(TESTS_CHANGED);
        let line = json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": self.thread.as_str(), "update": update}});
        let effects = line_in(model, &line);
        self.answer(model, effects);
    }
}

fn line_in(model: &mut Model, line: &Value) -> Vec<Effect> {
    step(model, Msg::Wire(WireEvent::Line(line.to_string())))
}
