//! The tests of each session's folder: one [`Bench`] a session, which says what to ask the server
//! and holds what it answered.

use std::collections::BTreeMap;

use serde_json::Value;
pub use yi_types::testing::{
    AcpTestsChanged, Bench, Found, Mark, Row, RunState, Test, TestFile, TestPlace, TestProblem,
    TestRun, TestRunner, TestState, TestsAsk, TestsOf, may_test, outline,
};
use yi_types::testing::{TESTS_METHOD, refusal};

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Asked, Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

/// How long a server that is changing workers is left before its list is asked for again.
const AGAIN: Millis = Millis(2_000);

/// What a person does to a session's tests.
#[derive(Debug, Clone, PartialEq)]
pub enum TestsAct {
    /// They are on screen.
    Want,
    Press(TestsAsk),
    /// The row at this place of the list.
    Pick(usize),
    /// Folds a file, or unfolds it.
    Turn(String),
    OnlyFailed(bool),
    /// The test named so in the file at this path.
    Go(String, String),
}

/// Every session's tests.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Benches {
    pub(super) of: BTreeMap<ThreadId, Bench>,
    /// No list is asked for before this.
    rest: Millis,
}

impl Benches {
    pub fn get(&self, thread: &ThreadId) -> Option<&Bench> {
        self.of.get(thread)
    }
}

impl Wire {
    pub(crate) fn test(&mut self, thread: ThreadId, act: TestsAct, out: &mut Vec<Request>) {
        let up = matches!(self.link, Link::Up { .. });
        let bench = self.benches.of.entry(thread).or_default();
        match act {
            TestsAct::Want => bench.want(),
            // Invariant: a run starts now or not at all; none waits for a connection.
            TestsAct::Press(ask) if up => {
                bench.press(ask);
                self.benches.rest = Millis(0);
            }
            TestsAct::Press(_) => bench.refuse("Not connected, so nothing was run."),
            TestsAct::Pick(at) => bench.pick(at),
            TestsAct::Turn(path) => bench.turn(&path),
            TestsAct::OnlyFailed(on) => bench.show_failed_only(on),
            TestsAct::Go(path, name) => bench.go(&path, &name),
        }
        self.send_tests(self.seen, out);
    }

    pub(crate) fn send_tests(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) || now < self.benches.rest {
            return;
        }
        let mut asks = Vec::new();
        for (thread, bench) in &mut self.benches.of {
            while let Some(ask) = bench.ask(thread.as_str()) {
                asks.push(ask);
            }
        }
        for (ask, params) in asks {
            let Ok(params) = serde_json::to_value(params) else {
                continue;
            };
            let id = self.call(TESTS_METHOD, params, now, out);
            let sent = self.pending.get_mut(&id).map(|pending| &mut pending.asked);
            if let Some(Asked::Tests { ask: number, .. }) = sent {
                *number = ask;
            }
        }
    }

    pub(crate) fn tested(
        &mut self,
        thread: &ThreadId,
        ask: u64,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        const BUSY: i64 = yi_types::testing::BUSY;
        let Some(bench) = self.benches.of.get_mut(thread) else {
            return;
        };
        match answer {
            Ok(result) => {
                let list = serde_json::from_value(result);
                bench.answered(
                    ask,
                    list.map_err(|why| format!("Yi's answer could not be read: {why}")),
                );
            }
            Err(Refusal::Server { code: BUSY, .. }) => {
                bench.unanswered(ask);
                self.benches.rest = Millis(at.0.saturating_add(AGAIN.0));
            }
            Err(Refusal::Server { code, message }) => {
                let error = serde_json::json!({"code": code, "message": message});
                bench.answered(ask, Err(refusal(&error)));
            }
            Err(Refusal::Lost | Refusal::Unsent | Refusal::TimedOut) => bench.lost(),
        }
        self.send_tests(at, out);
    }

    /// The server's word that tests of `thread` moved.
    pub(crate) fn tests_told(
        &mut self,
        thread: &ThreadId,
        notice: AcpTestsChanged,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        if let Some(bench) = self.benches.of.get_mut(thread) {
            bench.changed(notice);
            self.send_tests(at, out);
        }
    }

    /// A connection or a worker started over, so each list kept is asked for again.
    pub(crate) fn look_tests(
        &mut self,
        thread: Option<&ThreadId>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        for (of, bench) in &mut self.benches.of {
            if thread.is_none_or(|thread| thread == of) {
                bench.lost();
            }
        }
        self.send_tests(at, out);
    }
}

pub mod stand_in;
#[cfg(test)]
mod tests;
