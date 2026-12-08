//! Families of child agents for the table: two real recordings, and larger families written
//! line by line in the recordings' shape.

use yd_core::ids::Millis;
use yd_core::model::Model;
use yd_core::msg::{Msg, step};
use yd_core::wire::replay::{play, play_line};
use yd_ui::win::Hub;

use super::{ASKED, Script, THREAD, assistant, call, quote, recv, update, user};

/// A real server's turn whose ipython call starts one child, `sleeper`.
#[cfg(test)]
const ONE: &str = include_str!("../../../../../../fixtures/wire/child-turn.jsonl");
/// A real server's turn whose child, `asker`, asks its parent a question.
const ASKS: &str = include_str!("../../../../../../fixtures/wire/child-ask.jsonl");
/// The recorded thread of [`ASKS`], the step that started `asker`, and its next event number.
const ASKS_THREAD: &str = "01a1e628-45de-7eaf-9a73-d11b14f82bcf";
const ASKS_CALL: &str = "toolu_bdrk_01C7JSTjzHwZEggFsedrQEjc";
const ASKS_SEQ: u64 = 140;
/// The step that starts a written family.
pub(crate) const CALL: &str = "sp1";

/// Where a written child stands, with what its Now cell is read from.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Kid {
    /// The question it asks its parent.
    Asks(&'static str),
    /// The provider's error it ended on.
    Failed(&'static str),
    /// The host's note on its stall.
    Stuck(&'static str),
    /// The file its latest read names.
    Working(&'static str),
    Starting,
    /// Its answer.
    Done(&'static str),
}

/// Writes children into one thread as the server tells of them.
pub(crate) struct Kids<'a> {
    pub model: &'a mut Model,
    pub thread: &'a str,
    /// The thread's next `_yi/event` number.
    pub seq: u64,
    /// The step the trail names for them; none leaves them with no recorded step.
    pub by: Option<&'a str>,
    pub made: usize,
}

impl Kids<'_> {
    fn told(&mut self, body: &str) {
        let thread = self.thread;
        let frame = format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{thread}","update":{{{body}}}}}}}"#
        );
        // A line that does not decode leaves a child out, which the tests catch.
        let _ = play_line(self.model, &recv(&frame));
    }

    /// One more child named `name`: the server's update, its trail entry and its latest call.
    pub fn add(&mut self, name: &str, kid: Kid) -> &mut Self {
        let n = self.made;
        self.made = n.saturating_add(1);
        let id = format!("sub-{n:03}");
        let (state, calls, more) = match kid {
            Kid::Asks(question) => {
                let note = quote(&format!("asks {name}-1: {question}"));
                let flag = format!(r#","flag":{{"state":"needs_you","note":{note}}}"#);
                ("running", 1, flag)
            }
            Kid::Stuck(note) => {
                let flag = format!(r#","flag":{{"state":"stuck","note":{}}}"#, quote(note));
                ("running", 1, flag)
            }
            Kid::Failed(error) => {
                let exit = r#","exit":{"kind":"failed","class":"provider"},"elapsedMs":48000"#;
                ("error", 1, format!(r#"{exit},"error":{}"#, quote(error)))
            }
            Kid::Done(answer) => {
                let took = 60_000_u64.saturating_add(7_000_u64.saturating_mul(n as u64 % 17));
                let exit = format!(r#","exit":{{"kind":"completed"}},"elapsedMs":{took}"#);
                let answer = format!(r#","answerPreview":{}"#, quote(answer));
                ("completed", 2, format!("{exit}{answer}"))
            }
            Kid::Working(_) => ("running", 1, String::new()),
            Kid::Starting => ("running", 0, String::new()),
        };
        let task = quote(&format!("Read {name} and report what it does."));
        let session = format!("01a1e628-0000-7000-9000-{n:012}");
        self.told(&format!(
            r#""sessionUpdate":"_yi/subagent_update","activity":"executing","id":"{id}","name":"{name}","role":"reader","session":"{session}","status":"{state}","task":{task},"tokenCount":0,"toolUseCount":{calls}{more}"#
        ));
        if let Some(by) = self.by {
            self.told(&format!(
                r#""sessionUpdate":"_yi/committed","ancestors":[],"entry":{{"type":"custom","id":"01a1e628-0000-7000-8000-{n:012}","customType":"child","data":{{"event":"spawned","name":"{name}","id":"{id}","session":"{session}","path":"children/{id}/{session}.jsonl","brief":"91a00e43e8b8dc98e622857c3e284a5170ebc9c2fab6783beb16f21d5d38567e","spawnedBy":"{by}","role":"reader","task":{task}}},"parentId":"01a1e628-0000-7000-8000-000000000000","seq":11,"timestamp":1794862764243}}"#
            ));
        }
        if let Kid::Working(path) = kid {
            let seq = self.seq;
            self.seq = seq.saturating_add(1);
            self.told(&format!(
                r#""sessionUpdate":"_yi/event","seq":{seq},"childId":"{id}","event":{{"type":"tool_execution_start","toolCallId":"k{n}","toolName":"read","args":{{"path":"{path}"}}}}"#
            ));
        }
        self
    }
}

/// A thread whose turn made one ipython call, [`CALL`], that is still running.
fn spawning(model: &mut Model) -> u64 {
    let mut s = Script { model, seq: 0 };
    let asked = user(&quote(
        "Audit the two repositories and compare them for Yi.",
    ));
    let code = r#"{"code":"await rlm.run(brief, role='reader', partition=parts[i])"}"#;
    let made = assistant(&call(CALL, "ipython", code), 0, "0");
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/Development/yi","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .line(&update(r#""sessionUpdate":"state_update","state":"running""#))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_start","message":{made}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{made}}}"#))
        .event(&format!(
            r#"{{"type":"tool_execution_start","toolCallId":"{CALL}","toolName":"ipython","args":{code}}}"#
        ));
    s.seq
}

/// A written family under one step of a new thread, `took` after the step began. With no
/// `by` the trail names no step for them. The thread's next event number.
pub(crate) fn family(hub: &mut Hub, kids: &[(&str, Kid)], by: Option<&str>, took: u64) -> u64 {
    let seq = spawning(&mut hub.model);
    let mut written = Kids {
        model: &mut hub.model,
        thread: THREAD,
        seq,
        by,
        made: 0,
    };
    for (n, (name, kid)) in kids.iter().enumerate() {
        // Each child is first heard of a moment after the one before, so their clocks differ.
        let heard = (n as u64).saturating_mul(1_500).min(took);
        step(
            written.model,
            Msg::Tick(Millis(ASKED.saturating_add(heard))),
        );
        written.add(name, *kid);
    }
    let seq = written.seq;
    step(
        &mut hub.model,
        Msg::Tick(Millis(ASKED.saturating_add(took))),
    );
    seq
}

/// One child still reading under a step whose turn has ended, and a second turn after it.
#[cfg(test)]
pub(crate) fn outlived(hub: &mut Hub) {
    let seq = family(hub, &[("b", Kid::Working("b.rs"))], Some(CALL), 20_000);
    let mut s = Script {
        model: &mut hub.model,
        seq,
    };
    let ended = assistant(r#"{"type":"text","text":"b is reading."}"#, 1, "0");
    let asked = user(&quote("What is b reading?"));
    let said = assistant(r#"{"type":"text","text":"It is still on b.rs."}"#, 1, "0");
    s.at(ASKED.saturating_add(30_000))
        .event(&format!(
            r#"{{"type":"tool_execution_end","toolCallId":"{CALL}","toolName":"ipython","result":{{"content":[{{"type":"text","text":"started b"}}],"details":{{}}}},"isError":false}}"#
        ))
        .event(&format!(r#"{{"type":"message_start","message":{ended}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{ended}}}"#))
        .event(r#"{"type":"agent_end","messages":[]}"#)
        .at(ASKED.saturating_add(40_000))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_start","message":{said}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{said}}}"#))
        .event(r#"{"type":"agent_end","messages":[]}"#);
}

/// The real recording of one child a moment before it asks: it runs its first call.
pub(crate) fn one(hub: &mut Hub) {
    let lines: Vec<&str> = ASKS.lines().take(175).collect();
    let _ = play(&mut hub.model, &lines.join("\n"));
    let began = hub.model.now;
    step(
        &mut hub.model,
        Msg::Tick(Millis(began.0.saturating_add(14_000))),
    );
}

/// The other real recording up to its child's first words: one child that has not begun.
#[cfg(test)]
pub(crate) fn unbegun(hub: &mut Hub) {
    let lines: Vec<&str> = ONE.lines().take(129).collect();
    let _ = play(&mut hub.model, &lines.join("\n"));
}

/// That recording whole: its child was stopped from the app.
#[cfg(test)]
pub(crate) fn stopped(hub: &mut Hub) {
    let _ = play(&mut hub.model, ONE);
}

/// The real recording up to its child's question, then four written siblings of the same
/// step: two reading, one not begun, one done.
pub(crate) fn five(hub: &mut Hub) {
    let lines: Vec<&str> = ASKS.lines().take(177).collect();
    let _ = play(&mut hub.model, &lines.join("\n"));
    let began = hub.model.now;
    let mut written = Kids {
        model: &mut hub.model,
        thread: ASKS_THREAD,
        seq: ASKS_SEQ,
        by: Some(ASKS_CALL),
        made: 0,
    };
    written
        .add("server", Kid::Working("cairn/src/cairn/server"))
        .add("tasks", Kid::Working("dispatcher/prompting.py"))
        .add("workers", Kid::Starting)
        .add(
            "scheduler",
            Kid::Done("Dispatch considers only projects whose server summary status is active (scheduler.py:88), so a paused project is never offered work."),
        );
    step(
        &mut hub.model,
        Msg::Tick(Millis(began.0.saturating_add(52_000))),
    );
}

const QUESTION: &str =
    "server/side_questions.go and argv.go both parse the command line. Which one is live?";
const PARTS: [&str; 8] = [
    "intercept",
    "rewrite-flow",
    "task-archives",
    "egress-rules",
    "session-store",
    "prompt-cache",
    "tool-router",
    "lane-pool",
];

/// `working` reading, `starting` not begun and `done` finished children after the loud ones.
fn swarm(hub: &mut Hub, loud: &[(&str, Kid)], (working, starting, done): (usize, usize, usize)) {
    let mut kids: Vec<(String, Kid)> = Vec::new();
    kids.extend(loud.iter().map(|(name, kid)| ((*name).to_owned(), *kid)));
    let calm = [
        (working, Kid::Working("traffic/rewrite_flow.go:500-1500")),
        (starting, Kid::Starting),
        (
            done,
            Kid::Done("Read it whole; nothing there calls the scheduler."),
        ),
    ];
    for (count, kid) in calm {
        for n in 0..count {
            let part = PARTS.get(n % PARTS.len()).copied().unwrap_or("part");
            kids.push((format!("{part}-{}", n / PARTS.len() + 1), kid));
        }
    }
    let named: Vec<(&str, Kid)> = kids
        .iter()
        .map(|(name, kid)| (name.as_str(), *kid))
        .collect();
    family(hub, &named, Some(CALL), 362_000);
}

/// Fifty written children: one asks, one failed, one is stuck, the rest read or are done.
pub(crate) fn fifty(hub: &mut Hub) {
    let loud = [
        ("side-questions", Kid::Asks(QUESTION)),
        (
            "findings",
            Kid::Failed("provider error: 529 overloaded after 3 retries"),
        ),
        ("egress-guard-export", Kid::Stuck("no call for 4m 10s")),
    ];
    swarm(hub, &loud, (30, 2, 15));
}

/// 128 written children, two of them asking at once.
pub(crate) fn swarm_128(hub: &mut Hub) {
    let loud = [
        ("side-questions", Kid::Asks(QUESTION)),
        (
            "findings",
            Kid::Failed("provider error: 529 overloaded after 3 retries"),
        ),
        ("egress-guard-export", Kid::Stuck("no call for 4m 10s")),
        (
            "lane-audit",
            Kid::Asks("Two lanes claim src/lane.rs. Read the newer one, or both?"),
        ),
        (
            "ports",
            Kid::Failed("provider error: 529 overloaded after 3 retries"),
        ),
        (
            "cache-keys",
            Kid::Failed("provider error: 401 the key was refused"),
        ),
    ];
    swarm(hub, &loud, (70, 6, 46));
}
