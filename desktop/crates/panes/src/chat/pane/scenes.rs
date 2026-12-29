//! The pane's scenes: the mockup's conversation and two real recordings, stepped into the model.

use yd_core::ids::Millis;
use yd_core::model::Model;
use yd_core::msg::{Msg, step};
use yd_core::reduce::turns::CallId;
use yd_core::wire::replay::{play, play_line};
use yd_ui::win::Hub;

use yd_ui::pane::SCENE_PANE;

use super::Chat;

pub(crate) mod agents;
pub(crate) mod composer;
pub(crate) mod work;

/// The mockup's thread, by its address slug (record 3.9).
pub(crate) const THREAD: &str = "rate-limit-uploads";
/// 17:57:58 UTC on the mockup's day: the user's prompt of turn 2 (record 3.8).
const ASKED: u64 = 1_794_679_078_000;
/// Turn 1 began at 17:40:12, 1,066 seconds before turn 2.
const TURN_ONE: u64 = ASKED - 1_066_000;

const PROMPT: &str = include_str!("../../../../../fixtures/mockup/data/UM.json");
const ANSWER: &str = include_str!("../../../../../fixtures/mockup/data/A1.json");
const WRITING: &str = include_str!("../../../../../fixtures/mockup/data/A2.json");
const TURN: &str = include_str!("../../../../../fixtures/wire/turn.jsonl");
const ALLOW: &str = include_str!("../../../../../fixtures/wire/approval-allow.jsonl");
pub(crate) const TOOLS: &str = include_str!("../../../../../fixtures/wire/tools-turn.jsonl");
const PLAN: &str = include_str!("../../../../../fixtures/wire/plan-steps.jsonl");
/// A real server's two turns over one plan: made, asked, refused three times, finished, dropped.
pub(crate) const LIFE: &str = include_str!("../../../../../fixtures/wire/plan-life.jsonl");
const SWAMPED: &str = include_str!("../../../../../fixtures/wire/plan-swamped.jsonl");
/// A real server's turn whose list holds two groups of its own before the plan's.
const GROUPS: &str = include_str!("../../../../../fixtures/wire/plan-groups.jsonl");
/// A real server's turn: a TODO of three groups, a spec turned down, then made, then checked with
/// one request missing, then with all four met.
pub(crate) const SPEC: &str = include_str!("../../../../../fixtures/wire/spec-todo.jsonl");
/// A real server's goal, then a turn of three reads that ends on `ask_user`, then the answer.
pub(crate) const ASK: &str = include_str!("../../../../../fixtures/wire/ask-goal.jsonl");
/// A real server with no thread: it is up and lists none.
const NONE: &str = include_str!("../../../../../fixtures/wire/empty-list.jsonl");

/// [`ASK`] up to the answer: the turn ended on its two questions.
pub(crate) fn asked(hub: &mut Hub) {
    let prompts = ASK.split_inclusive('\n').enumerate();
    let mut prompts = prompts.filter(|(_, line)| line.contains("\"method\": \"session/prompt\""));
    let answer = prompts.nth(1).map_or(0, |(at, _)| at);
    let part: String = ASK.split_inclusive('\n').take(answer).collect();
    let _ = play(&mut hub.model, &part);
}

/// The whole of [`ASK`]: the question answered and the answer's turn done.
pub(crate) fn answered(hub: &mut Hub) {
    let _ = play(&mut hub.model, ASK);
}

/// Yi is up and has no thread, so the pane has none to show.
pub fn empty(hub: &mut Hub) {
    let _ = play(&mut hub.model, NONE);
}

/// A JSON string literal of `text`.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A page string as Markdown: its inline code marks become backticks and the caret goes.
fn markdown(page: &str) -> String {
    page.trim()
        .replace("<code>", "`")
        .replace("</code>", "`")
        .replace("<span class=\\\"caret\\\"></span>", "")
}

fn recv(frame: &str) -> String {
    format!(r#"{{"dir":"recv","frame":{frame}}}"#)
}

fn update(body: &str) -> String {
    recv(&format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{THREAD}","update":{{{body}}}}}}}"#
    ))
}

/// The record's model, with its usage and cost: output tokens and dollars.
fn assistant(content: &str, output: u64, cost: &str) -> String {
    format!(
        r#"{{"role":"assistant","content":[{content}],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-5-5","usage":{{"input":0,"output":{output},"cacheRead":0,"cacheWrite":0,"totalTokens":{output},"cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":{cost}}}}},"stopReason":"stop","timestamp":0}}"#
    )
}

fn user(text: &str) -> String {
    format!(r#"{{"role":"user","content":{text},"timestamp":0,"attribution":"user"}}"#)
}

fn call(id: &str, name: &str, args: &str) -> String {
    format!(r#"{{"type":"toolCall","id":"{id}","name":"{name}","arguments":{args}}}"#)
}

/// Steps lines into the model, each at its own time.
struct Script<'a> {
    model: &'a mut Model,
    seq: u64,
}

impl Script<'_> {
    fn at(&mut self, at: u64) -> &mut Self {
        step(self.model, Msg::Tick(Millis(at)));
        self
    }

    fn line(&mut self, line: &str) -> &mut Self {
        // A scene line that does not decode is a scene bug the tests catch by what is missing.
        let _ = play_line(self.model, line);
        self
    }

    fn event(&mut self, event: &str) -> &mut Self {
        self.child_event("", event)
    }

    fn child_event(&mut self, child: &str, event: &str) -> &mut Self {
        let seq = self.seq;
        self.seq = seq.saturating_add(1);
        let child = if child.is_empty() {
            String::new()
        } else {
            format!(r#","childId":"{child}""#)
        };
        self.line(&update(&format!(
            r#""sessionUpdate":"_yi/event","seq":{seq}{child},"event":{event}"#
        )))
    }

    fn tool(&mut self, at: u64, call: [&str; 3], output: &str, details: &str) -> &mut Self {
        self.ran(at, 50, call, output, details)
    }

    /// A call that began at `at` and answered `took` later.
    fn ran(
        &mut self,
        at: u64,
        took: u64,
        call: [&str; 3],
        output: &str,
        details: &str,
    ) -> &mut Self {
        let [id, name, args] = call;
        let end = format!(
            r#"{{"type":"tool_execution_end","toolCallId":"{id}","toolName":"{name}","result":{{"content":[{{"type":"text","text":{}}}],"details":{details}}},"isError":false}}"#,
            quote(output)
        );
        self.at(at)
            .event(&format!(
                r#"{{"type":"tool_execution_start","toolCallId":"{id}","toolName":"{name}","args":{args}}}"#
            ))
            .at(at.saturating_add(took))
            .event(&end)
    }
}

/// The mockup's conversation (record 3.8) as the server sends it: turn 2's steps and answer,
/// a child's ask with a second queued behind it, and the next answer streaming.
pub(crate) fn mockup(hub: &mut Hub) {
    offering(hub, "");
}

/// [`mockup`] whose asks offer Never too. Yi's server offers three answers today; this is the
/// fourth the protocol has, so the card is seen with all four.
pub(crate) fn four_answers(hub: &mut Hub) {
    offering(
        hub,
        r#",{"optionId":"reject_always","name":"Never","kind":"reject_always"}"#,
    );
}

/// The mockup's conversation, each ask offering allow once, always and reject, then `more`.
fn offering(hub: &mut Hub, more: &str) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    let options = r#"[{"configId":"model","name":"Model","type":"select","currentValue":"anthropic/claude-opus-5-5","options":[{"value":"anthropic/claude-opus-5-5","name":"Opus 5.5"}]},{"configId":"thought_level","name":"Thinking level","type":"select","currentValue":"high","options":[{"value":"high","name":"High"}]},{"configId":"mode","name":"Permission mode","type":"select","currentValue":"ask","options":[{"value":"ask","name":"ask"}]}]"#;
    s.at(TURN_ONE)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":{options}}}}}"#
        )))
        .line(&update(r#""sessionUpdate":"_yi/name","name":"Rate-limit the upload endpoint""#))
        .line(&update(r#""sessionUpdate":"_yi/workdir","cwd":"~/atlas-api","lane":null"#));
    let title = quote("Rate-limit the upload endpoint");
    let found = format!(
        r#"{{"type":"text","text":{}}}"#,
        quote("Found the upload route.")
    );
    s.event(r#"{"type":"agent_start"}"#)
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            user(&title)
        ))
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            user(&title)
        ))
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            assistant("", 0, "0")
        ))
        .at(TURN_ONE + 9_000)
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            assistant(&found, 0, "0")
        ));
    // Three files were in context (record 3.8); the server stores them as addresses after
    // the words typed. The record names no files, so these are the turn's own.
    let typed = PROMPT.trim().strip_suffix('"').unwrap_or(PROMPT);
    let prompt = &format!(
        "{typed} yi://file/src/routes/upload.rs yi://file/src/middleware/mod.rs yi://file/src/main.rs\""
    );
    const READ: &str = r#"{"path":"src/routes/upload.rs"}"#;
    const GREP: &str = r#"{"pattern":"RateLimit"}"#;
    const NEW: &str = r#"{"path":"src/middleware/rate_limit.rs"}"#;
    const EDIT: &str = r#"{"path":"src/routes/upload.rs"}"#;
    let calls = [
        call("c1", "read", READ),
        call("c2", "grep", GREP),
        call("c3", "edit", NEW),
        call("c4", "edit", EDIT),
    ]
    .join(",");
    // The record gives only a read's line count and a search's match count, so each line is
    // its own number.
    let lines: Vec<String> = (1..=84).map(|n| n.to_string()).collect();
    s.at(ASKED)
        .line(&update(
            r#""sessionUpdate":"state_update","state":"running""#,
        ))
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            user(prompt)
        ))
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            user(prompt)
        ))
        .at(ASKED + 100)
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            assistant("", 0, "0")
        ))
        .at(ASKED + 200)
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            assistant(&calls, 0, "0")
        ))
        .tool(ASKED + 1_000, ["c1", "read", READ], &lines.join("\n"), "{}")
        .tool(ASKED + 2_000, ["c2", "grep", GREP], "1\n2\n3", "{}")
        .tool(
            ASKED + 3_000,
            ["c3", "edit", NEW],
            "",
            r#"{"added":48,"removed":0,"patch":"--- /dev/null\n+++ b/src/middleware/rate_limit.rs\n"}"#,
        )
        .tool(
            ASKED + 3_100,
            ["c4", "edit", EDIT],
            "",
            r#"{"added":6,"removed":1}"#,
        );
    let answer = format!(r#"{{"type":"text","text":{}}}"#, markdown(ANSWER));
    s.at(ASKED + 3_200)
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            assistant("", 0, "0")
        ))
        .at(ASKED + 3_400)
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            assistant(&answer, 612, "0.38")
        ))
        .line(&update(
            r#""sessionUpdate":"usage_update","used":41200,"size":200000"#,
        ));
    let child = r#""sessionUpdate":"_yi/subagent_update","id":"tests-upload","name":"Tests · upload","status":"running","activity":"waiting","toolUseCount":0,"tokenCount":0,"task":"to check the 429 answer""#;
    let test = call("c5", "bash", r#"{"command":"cargo test -p api upload::"}"#);
    let ask = |id: &str| {
        recv(&format!(
            r#"{{"jsonrpc":"2.0","id":"{id}","method":"session/request_permission","params":{{"sessionId":"{THREAD}","title":"bash requires permission","description":"sandbox on · no network · writes nothing · about 20 s","options":[{{"optionId":"allow_once","name":"Allow once","kind":"allow_once"}},{{"optionId":"allow_always","name":"Always allow","kind":"allow_always"}},{{"optionId":"reject_once","name":"Reject","kind":"reject_once"}}{more}]}}}}"#
        ))
    };
    s.at(ASKED + 4_000)
        .line(&update(child))
        .child_event(
            "tests-upload",
            &format!(r#"{{"type":"message_end","message":{}}}"#, assistant(&test, 0, "0")),
        )
        .line(&ask("perm-1"))
        .event(r#"{"type":"permission_requested","toolCallId":"c5","title":"bash requires permission","description":"sandbox on · no network · writes nothing · about 20 s"}"#)
        .line(&update(r#""sessionUpdate":"state_update","state":"requires_action""#))
        .at(ASKED + 5_000)
        .line(&ask("perm-2"));
    let writing = format!(
        r#"{{"type":"message_update","assistantMessageEvent":{{"type":"text_delta","contentIndex":0,"delta":{}}}}}"#,
        markdown(WRITING)
    );
    s.at(ASKED + 44_000)
        .event(&format!(r#"{{"type":"message_start","message":{}}}"#, assistant("", 76, "0")))
        .event(r#"{"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":0}}"#)
        .event(&writing)
        .at(ASKED + 46_000);
}

/// The mockup's state with the second ask of the queue shown.
pub(crate) fn queue(hub: &mut Hub) {
    mockup(hub);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.pick = 1;
    }
}

/// The real turn recording, stopped while the answer streams.
pub(crate) fn streaming(hub: &mut Hub) {
    for line in TURN.lines() {
        let _ = play_line(&mut hub.model, line);
        if line.contains("\"text_delta\"") {
            break;
        }
    }
}

/// The real approval recording, played whole: the ask was allowed and the command ran.
pub(crate) fn allowed(hub: &mut Hub) {
    let _ = play(&mut hub.model, ALLOW);
}

/// The recorded turn of bash, read, grep, ipython and edit calls, with a command, a read, a
/// failed cell and the edit open.
pub(crate) fn tools(hub: &mut Hub) {
    let _ = play(&mut hub.model, TOOLS);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.steps = ["t1", "t2", "t5", "t7"].map(CallId::new).to_vec();
    }
}

/// A recorded turn that lists three todos and names its todo on each call: the whole of it.
pub(crate) fn planned(hub: &mut Hub) {
    let _ = play(&mut hub.model, PLAN);
}

/// The same turn up to the commit's result: the first step is done and the second is in hand.
pub(crate) fn planning(hub: &mut Hub) {
    let landed = "\"type\":\"tool_execution_end\",\"toolCallId\":\"p3\"";
    let lines = PLAN.split_inclusive('\n');
    let upto = lines.clone().position(|line| line.contains(landed));
    let part: String = lines
        .take(upto.map_or(0, |at| at.saturating_add(1)))
        .collect();
    let _ = play(&mut hub.model, &part);
}

/// [`LIFE`] up to the `nth` line (counted from one) that holds `needle`, that line left out.
pub(crate) fn life_before(needle: &str, nth: usize) -> String {
    let lines = LIFE.split_inclusive('\n');
    let hits = lines
        .clone()
        .enumerate()
        .filter(|(_, line)| line.contains(needle));
    let upto = hits.map(|(at, _)| at).nth(nth.saturating_sub(1));
    lines.take(upto.unwrap_or(usize::MAX)).collect()
}

/// The plan just made: its goal, its five steps and what each comes after.
pub(crate) fn plan_made(hub: &mut Hub) {
    let _ = play(&mut hub.model, &life_before("\"call-2\"", 1));
}

/// The first turn ended on a step that asks the person, with three answers.
pub(crate) fn plan_needs_you(hub: &mut Hub) {
    let _ = play(
        &mut hub.model,
        &life_before("\"method\":\"session/prompt\"", 2),
    );
}

/// The answer started the step; its finish was refused three times in a row.
pub(crate) fn plan_refused(hub: &mut Hub) {
    let _ = play(&mut hub.model, &life_before("\"call-7\"", 1));
}

/// The step failed, started again and finished with its checks passed.
pub(crate) fn plan_finished(hub: &mut Hub) {
    let _ = play(&mut hub.model, &life_before("\"call-10\"", 1));
}

/// The whole recording: the last step dropped with its reason.
pub(crate) fn plan_dropped(hub: &mut Hub) {
    let _ = play(&mut hub.model, LIFE);
}

/// [`LIFE`]'s thread, its list replaced by the one a phone showed: six done, five open, nine
/// dropped.
pub(crate) fn plan_swamped(hub: &mut Hub) {
    let _ = play(&mut hub.model, LIFE);
    let _ = play(&mut hub.model, SWAMPED);
}

/// Two finished groups of the session's own, then the plan's with its second step in hand.
pub(crate) fn plan_groups(hub: &mut Hub) {
    let _ = play(&mut hub.model, GROUPS);
}

/// [`SPEC`] up to the end of `call`. A recording keeps no clock, so the calls that slept move it
/// by how long the server says they took.
fn spec_until(hub: &mut Hub, call: &str) {
    let ended = "\"type\": \"tool_execution_end\"";
    for line in SPEC.lines() {
        if line.contains(ended) {
            let took = line.split("\"durationMs\": ").nth(1).unwrap_or_default();
            let digits: String = took.chars().take_while(char::is_ascii_digit).collect();
            let ms = digits.parse().unwrap_or(0);
            hub.model.now.0 = hub.model.now.0.saturating_add(ms);
        }
        let _ = yd_core::wire::replay::play_line(&mut hub.model, line);
        if line.contains(ended) && line.contains(&format!("\"toolCallId\": \"{call}\"")) {
            return;
        }
    }
}

/// The spec just made, after one turned down; no request is checked yet.
pub(crate) fn spec_new(hub: &mut Hub) {
    spec_until(hub, "s2");
}

/// Three of the four requests are met.
pub(crate) fn spec_missing(hub: &mut Hub) {
    spec_until(hub, "s3");
}

/// The report was written again after the check read it.
pub(crate) fn spec_stale(hub: &mut Hub) {
    spec_until(hub, "w3");
}

/// The turn is over with every request met.
pub(crate) fn spec_met(hub: &mut Hub) {
    spec_until(hub, "");
}

/// A thread of `turns` turns, each a prompt and its answer, as the server streams them.
pub(crate) fn long(hub: &mut Hub, turns: u64) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(TURN_ONE)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .line(&update(r#""sessionUpdate":"_yi/workdir","cwd":"~/atlas-api","lane":null"#));
    for turn in 0..turns {
        let asked = user(&quote(&format!("Question {turn}")));
        let said = format!(
            r#"{{"type":"text","text":{}}}"#,
            quote(&format!("Answer {turn}"))
        );
        s.at(TURN_ONE.saturating_add(turn.saturating_mul(1_000)))
            .event(r#"{"type":"agent_start"}"#)
            .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
            .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
            .event(&format!(
                r#"{{"type":"message_start","message":{}}}"#,
                assistant("", 0, "0")
            ))
            .event(&format!(
                r#"{{"type":"message_end","message":{}}}"#,
                assistant(&said, 1, "0")
            ))
            .event(r#"{"type":"agent_end","messages":[]}"#);
    }
}

/// The compound command [`dogfood`]'s second call asks to run.
#[cfg(test)]
pub(crate) const LONG: &str = "git status --short && git add -A && git commit -m \"Add the --by flag with a test\" && cargo test 2>&1 | tail -20";

/// The relay's model as the dogfood server named it, its effort and its mode.
#[cfg(test)]
const DOGFOOD_OPTIONS: &str = r#"[{"configId":"model","name":"Model","type":"select","currentValue":"bedrock/claude-sonnet-5-5","options":[{"value":"anthropic/claude-opus-5-5","name":"Anthropic · Claude Opus 5.5"},{"value":"bedrock/claude-sonnet-5-5","name":"Bedrock · Claude Sonnet 5.5"}]},{"configId":"thought_level","name":"Thinking level","type":"select","currentValue":"high","options":[{"value":"low","name":"low"},{"value":"high","name":"high"}]},{"configId":"mode","name":"Permission mode","type":"select","currentValue":"ask","options":[{"value":"ask","name":"ask"}]}]"#;

/// The dogfood round's thread: a finished turn, then a turn whose edit waits on its ask,
/// with the edit's diff as Yi sends it, and a compound command behind it.
#[cfg(test)]
pub(crate) fn dogfood(hub: &mut Hub) {
    edit_asked(hub, UNDER_SRC);
}

/// The answers Yi's grants give an edit under `src/`, and one at the tree's root.
#[cfg(test)]
const UNDER_SRC: &str = r#"[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},{"optionId":"allow_always","name":"Always allow edits under src","kind":"allow_always"},{"optionId":"allow_always_1","name":"Always allow edits anywhere in this tree","kind":"allow_always"},{"optionId":"reject_once","name":"Reject","kind":"reject_once"}]"#;
#[cfg(test)]
const AT_ROOT: &str = r#"[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},{"optionId":"allow_always","name":"Always allow this exact call","kind":"allow_always"},{"optionId":"allow_always_1","name":"Always allow edits anywhere in this tree","kind":"allow_always"},{"optionId":"reject_once","name":"Reject","kind":"reject_once"}]"#;

/// [`dogfood`] with the answers Yi offers an edit at the tree's root.
#[cfg(test)]
pub(crate) fn at_root(hub: &mut Hub) {
    edit_asked(hub, AT_ROOT);
}

#[cfg(test)]
fn edit_asked(hub: &mut Hub, options: &str) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(TURN_ONE)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/w/tally","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":{DOGFOOD_OPTIONS}}}}}"#
        )))
        .line(&update(r#""sessionUpdate":"_yi/workdir","cwd":"/w/tally","lane":null"#));
    let asked = user(&quote("What does this project do?"));
    let said = format!(
        r#"{{"type":"text","text":{}}}"#,
        quote("Tally sums CSV text.")
    );
    s.event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
        .at(TURN_ONE + 1_000)
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            assistant("", 0, "0")
        ))
        .at(TURN_ONE + 26_000)
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            assistant(&said, 0, "0")
        ))
        .event(r#"{"type":"agent_end","messages":[]}"#);
    let edit = r#"{"patch":"[src/main.rs#1D52]\nPUT 3.=3:\n+fn main() {\n+}"}"#;
    let bash = format!(r#"{{"command":{}}}"#, quote(LONG));
    let calls = [call("e1", "edit", edit), call("b1", "bash", &bash)].join(",");
    let asked = user(&quote("Add the --by flag from the README, with a test."));
    s.at(ASKED)
        .line(&update(
            r#""sessionUpdate":"state_update","state":"running""#,
        ))
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
        .event(&format!(
            r#"{{"type":"message_start","message":{}}}"#,
            assistant("", 0, "0")
        ))
        .event(&format!(
            r#"{{"type":"message_end","message":{}}}"#,
            assistant(&calls, 0, "0")
        ))
        .event(&format!(
            r#"{{"type":"tool_execution_start","toolCallId":"e1","toolName":"edit","args":{edit}}}"#
        ));
    // The diff Yi's permission bridge sends: a git patch naming the absolute path.
    let patch = quote(
        "--- a//w/home/.yi/lanes/18353d274aaa73f1/0/src/main.rs\n+++ b//w/home/.yi/lanes/18353d274aaa73f1/0/src/main.rs\n@@ -1,2 +1,3 @@\n use std::io::Read;\n-fn main() {}\n+fn main() {\n+}\n",
    );
    let subject = format!(
        r#"{{"type":"tool_call","toolCall":{{"toolCallId":"e1","content":[{{"type":"diff","changes":[{{"operation":"modify","path":"/w/home/.yi/lanes/18353d274aaa73f1/0/src/main.rs"}}],"patch":{{"format":"git_patch","text":{patch}}}}}]}}}}"#
    );
    s.at(ASKED + 2_000)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":"perm-e1","method":"session/request_permission","params":{{"sessionId":"{THREAD}","title":"edit requires permission","description":"tool invocation is not read-only: edit","options":{options},"subject":{subject}}}}}"#
        )))
        .event(r#"{"type":"permission_requested","toolCallId":"e1","title":"edit requires permission","description":"tool invocation is not read-only: edit"}"#)
        .line(&update(r#""sessionUpdate":"state_update","state":"requires_action""#))
        .at(ASKED + 9_000);
}

/// [`dogfood`] with its edit allowed: the compound command waits on its ask.
#[cfg(test)]
pub(crate) fn commanding(hub: &mut Hub) {
    dogfood(hub);
    let mut s = Script {
        model: &mut hub.model,
        seq: 12,
    };
    let bash = format!(r#"{{"command":{}}}"#, quote(LONG));
    let why = quote(&format!("tool invocation is not read-only: {LONG}"));
    let options = r#"[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},{"optionId":"allow_always","name":"Always allow","kind":"allow_always"},{"optionId":"reject_once","name":"Reject","kind":"reject_once"}]"#;
    s.at(ASKED + 10_000)
        .event(r#"{"type":"permission_resolved","toolCallId":"e1","allowed":true}"#)
        .line(&update(r#""sessionUpdate":"state_update","state":"running""#))
        .tool(ASKED + 11_000, ["e1", "edit", "{}"], "updated", r#"{"added":2,"removed":1}"#)
        .at(ASKED + 12_000)
        .event(&format!(
            r#"{{"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{bash}}}"#
        ))
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":"perm-b1","method":"session/request_permission","params":{{"sessionId":"{THREAD}","title":"bash requires permission","description":{why},"options":{options}}}}}"#
        )))
        .event(&format!(
            r#"{{"type":"permission_requested","toolCallId":"b1","title":"bash requires permission","description":{why}}}"#
        ))
        .line(&update(r#""sessionUpdate":"state_update","state":"requires_action""#))
        .at(ASKED + 20_000);
}

/// A turn a model ended with `answer`, its words also written beside the call: the host then
/// appends the answer as a reply of its own. The messages are a real session file's.
#[cfg(test)]
pub(crate) fn answered_beside(hub: &mut Hub) {
    answering(hub, "Four.", "Four.");
}

/// [`answered_beside`] with other words beside the call than the answer it gives.
#[cfg(test)]
pub(crate) fn answered_apart(hub: &mut Hub) {
    answering(hub, "Adding the two.", "Four.");
}

/// The recorded answer turn, the call's text `beside` and its summary `summary`.
#[cfg(test)]
fn answering(hub: &mut Hub, beside: &str, summary: &str) {
    let asked = r#""Reply with one short sentence: what is 2+2?""#;
    asked_in(hub, asked, beside, summary);
}

/// [`answering`] a prompt stored as two text parts, as a prompt with a rule beside it is.
#[cfg(test)]
pub(crate) fn asked_in_parts(hub: &mut Hub) {
    let parts = r#"[{"type":"text","text":"Only for this session"},{"type":"text","text":"Reply with one word: what is 1+1?"}]"#;
    asked_in(hub, parts, "Two.", "Two.");
}

#[cfg(test)]
fn asked_in(hub: &mut Hub, content: &str, beside: &str, summary: &str) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/w/tally","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":{DOGFOOD_OPTIONS}}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#);
    let asked =
        format!(r#"{{"role":"user","content":{content},"timestamp":0,"attribution":"user"}}"#);
    let call = r#"{"role":"assistant","content":[{"type":"text","text":"BESIDE"},{"type":"toolCall","id":"call_0","name":"answer","arguments":{"summary":"SUMMARY"}}],"api":"openai-completions","provider":"openrouter","model":"deepseek/deepseek-v4.1-flash-1017","usage":{"input":32910,"output":39,"cacheRead":0,"cacheWrite":0,"reasoning":1,"totalTokens":32949,"cost":{"input":0.0006582,"output":7.8e-06,"cacheRead":0.0,"cacheWrite":0.0,"total":0.0008658}},"stopReason":"toolUse","rawStopReason":"tool_calls","timestamp":1797192790829}"#;
    let call = call.replace("BESIDE", beside).replace("SUMMARY", summary);
    let result = r#"{"role":"toolResult","toolCallId":"call_0","toolName":"answer","content":[{"type":"text","text":"Answer delivered; the turn ends."}],"details":{"durationMs":0,"outBytes":32},"isError":false,"timestamp":0}"#;
    let appended = r#"{"role":"assistant","content":[{"type":"text","text":"SUMMARY"}],"api":"openai-completions","provider":"openrouter","model":"deepseek/deepseek-v4.1-flash-1017","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0},"unknown":true},"stopReason":"stop","timestamp":1797192790829}"#;
    let appended = appended.replace("SUMMARY", summary);
    for message in [asked.as_str(), call.as_str()] {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    }
    let args = format!(r#"{{"summary":"{summary}"}}"#);
    s.ran(
        ASKED + 12_000,
        0,
        ["call_0", "answer", args.as_str()],
        "Answer delivered; the turn ends.",
        "{}",
    );
    for message in [result, appended.as_str()] {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    }
    s.event(r#"{"type":"agent_end","messages":[]}"#)
        .line(&update(r#""sessionUpdate":"state_update","state":"idle""#));
}

/// [`dogfood`] with a prompt whose one word is longer than the pane is wide.
#[cfg(test)]
pub(crate) fn long_word(hub: &mut Hub) {
    dogfood(hub);
    let mut s = Script {
        model: &mut hub.model,
        seq: 12,
    };
    let asked = user(&quote(
        "See `src/very/long/module/path/with_a_really_long_name_that_keeps_going.rs` now",
    ));
    s.at(ASKED + 10_000)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#));
}

/// [`dogfood`] answered with a bare number and its full stop, as a model answers a sum.
#[cfg(test)]
pub(crate) fn bare_number(hub: &mut Hub) {
    dogfood(hub);
    let mut s = Script {
        model: &mut hub.model,
        seq: 12,
    };
    let asked = user(&quote("Reply with one short sentence: what is 3+3?"));
    let said = assistant(r#"{"type":"text","text":"6."}"#, 4, "0.00001");
    s.at(ASKED + 10_000);
    for message in [asked, said] {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    }
}

/// [`commanding`] stopped while its ask waits: the command ends as Yi ends one a stop caught.
#[cfg(test)]
pub(crate) fn stopped(hub: &mut Hub) {
    commanding(hub);
    let mut s = Script {
        model: &mut hub.model,
        seq: 17,
    };
    let aborted = r#"{"role":"assistant","content":[],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-5-5","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}},"stopReason":"aborted","timestamp":0}"#;
    s.at(ASKED + 45_500)
        .event(r#"{"type":"tool_execution_end","toolCallId":"b1","toolName":"bash","result":{"content":[{"type":"text","text":"[command aborted]\nexit code: -1"}],"details":{}},"isError":true}"#)
        .event(&format!(r#"{{"type":"message_start","message":{aborted}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{aborted}}}"#))
        .event(r#"{"type":"agent_end","messages":[]}"#)
        .line(&idle());
}

/// A turn that meets each kind of notice once: three host words to the model, a spend alert, an
/// advisor's hold, a finished child and a start the lane pool refused, as the server sends them.
pub(crate) fn notices(hub: &mut Hub) {
    let custom = |kind: &str, text: &str, details: &str| {
        let content = quote(text);
        format!(
            r#"{{"role":"custom","customType":"{kind}","content":{content},"display":true{details},"timestamp":0}}"#
        )
    };
    let child = quote(
        "[subagent scout (01a2f3c9) finished]\nLast answer: the parser is fixed and its three tests pass.",
    );
    let messages = [
        user(&quote("Ship the notice kinds")),
        custom("reminder", "Relevant: skill://plan (matched \"plan\")", ""),
        custom(
            "agent_message",
            "<agent_message from=\"alice\">\nthe lane is merged; rebase before you push\n</agent_message>",
            r#","details":{"from":"alice","to":"bob","kind":"inform"}"#,
        ),
        custom("goal_prompt", "The goal has reached its token budget.", ""),
        custom(
            "advice",
            "<advice note=\"asked by the person\">\nAsked: one table per tenant?\nopenai/gpt-6.1-sol · 41 s · $0.070 · history://advisor-1f\n\nchange course\n\n1. The nightly report joins across tenants (reports/nightly.py:88).\n\nI could not see how many tenants you expect.\n</advice>",
            "",
        ),
        custom(
            "spend_alert",
            "[spend] this session $57.13, past the alert at $50.00; the next alert is at $75.00.",
            "",
        ),
        custom(
            "advisory",
            "<advisory severity=\"hold\" guidance=\"ask\">pending bash call is irreversible.</advisory>",
            "",
        ),
        format!(
            r#"{{"role":"user","content":{child},"timestamp":0,"attribution":{{"host":"lifecycle"}}}}"#
        ),
    ];
    said(hub, &messages);
    let refused = quote(
        "the session could not start: lane: git worktree add -q --lock -B yi/01a22b49 exited 128: fatal: 'yi/01a22b49' is already used by worktree at '~/.yi/lanes/8/24'\n [refusal:lane]",
    );
    let mut s = Script {
        model: &mut hub.model,
        seq: 100,
    };
    s.at(ASKED + 4_000).line(&update(&format!(
        r#""sessionUpdate":"_yi/notice","text":{refused}"#
    )));
}

/// A person's message saying `words`, and a finished answer saying them.
#[cfg(test)]
pub(crate) fn asks(words: &str) -> String {
    user(&quote(words))
}

#[cfg(test)]
pub(crate) fn says(words: &str) -> String {
    assistant(
        &format!(r#"{{"type":"text","text":{}}}"#, quote(words)),
        12,
        "0.01",
    )
}

/// An answer that is one call of the tool `name`.
#[cfg(test)]
pub(crate) fn calls(name: &str, args: &str) -> String {
    assistant(&call("call_0", name, args), 12, "0.01")
}

/// A thread whose turn holds `messages`, each a message's JSON.
pub(crate) fn said(hub: &mut Hub, messages: &[String]) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#);
    for message in messages {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    }
}

/// The note a real session of 2026-12 began with, its names as they were.
#[cfg(test)]
const REVIVED: &str = "<ipython_state_restored>\nYour IPython kernel state was revived from your previous session. These names are available again: bad, c, cnt, collections, d, fs, glob, hits, i, idx, json, l, m, os, p, prompts, re, root, sid, t, titles, ts, txt, types, usermsgs.\nThese could not be restored and must be recreated if needed: rows, raw. Why each failed: _yi_restore_failures.\n</ipython_state_restored>";

#[cfg(test)]
pub(crate) fn revived(hub: &mut Hub) {
    let note = quote(REVIVED);
    said(
        hub,
        &[format!(
            r#"{{"role":"user","content":{note},"timestamp":0,"attribution":{{"host":"restore"}}}}"#
        )],
    );
}

/// [`notices`] with the words to the model opened.
pub(crate) fn notices_open(hub: &mut Hub) {
    notices(hub);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.steps = vec![CallId::new("notes.1")];
    }
}

/// What the bash tool writes for a command that outlived its wait, as the model reads it.
const BECAME: &str = "[still running after 60s: now job 26, killed 600s after it started (timeout_secs) or by an interrupt (Esc, the deadline). Its result reaches you on its own when it exits, starting your next turn: end the turn rather than sleep or poll; bash job=26 wait=<s> waits for it now.]\ncargo fmt --all --check\n    Checking yi-tui v0.2.0";

/// Background jobs as the server tells of them: one that became a job, was waited on and
/// failed; one whose result arrived on its own; one still running under an open wait.
pub(crate) fn waits(hub: &mut Hub) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#);
    let said = |s: &mut Script, message: &str| {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    };
    let calling = |s: &mut Script, id: &str, args: &str| {
        said(s, &assistant(&call(id, "bash", args), 0, "0"));
    };
    said(&mut s, &user(&quote("Run the gate, then the whole suite")));
    let gate = r#"{"command":"just check","wait":60,"timeout_secs":600}"#;
    calling(&mut s, "c1", gate);
    s.ran(
        ASKED + 1_000,
        60_000,
        ["c1", "bash", gate],
        BECAME,
        r#"{"job":26,"backgrounded":true,"timeoutSecs":600,"afterMs":60000}"#,
    );
    let wait = r#"{"job":26,"wait":240}"#;
    calling(&mut s, "c2", wait);
    s.ran(
        ASKED + 62_000,
        39_000,
        ["c2", "bash", wait],
        "job 26 finished (exit 1): just check\ncargo fmt --all --check\nerror: 2 files would be reformatted",
        r#"{"job":26,"exitCode":1,"externalSource":null}"#,
    );
    let arrived = quote(
        "<async_result job=\"25\" ran=\"99s\" limit=\"600s\" after=\"60s\">job 25 finished (exit 0): just baseline\nbaselines: 3 moved</async_result>",
    );
    said(
        &mut s,
        &format!(
            r#"{{"role":"user","content":{arrived},"timestamp":0,"attribution":{{"host":"job"}}}}"#
        ),
    );
    // A watcher's wake as `clock::wake_message` writes it: shown, with the record it ended on.
    let watched = format!(
        r#"{{"role":"custom","customType":"heartbeat_prompt","content":{},"display":true,"details":{{"jobId":"watch-2a18f914","runCount":55,"watcher":{{"spec":{{"probe":"python3 scripts/forge_pr.py pr status 2473","everyMs":10000}},"lastOutput":"success  gate (desktop)\nsuccess  gate (test)","probeCount":56,"transientErrors":0,"triggered":"succeeded","triggerReason":"no row says pending","changes":[{{"at":1001000,"saw":"pending  gate (lint) · gate (test)"}},{{"at":1150000,"saw":"pending  gate (test)"}}],"changed":5}},"createdAt":1000000,"firedAt":1560000}},"timestamp":0}}"#,
        quote(
            "<watcher job=\"watch-2a18f914\" trigger=\"succeeded\" todo=\"merge\">unblocked todo merge.</watcher>"
        )
    );
    said(&mut s, &watched);
    let suite = r#"{"command":"cargo nextest run --workspace","wait":60,"timeout_secs":600}"#;
    calling(&mut s, "c3", suite);
    s.ran(
        ASKED + 110_000,
        60_000,
        ["c3", "bash", suite],
        &BECAME
            .replace("job 26", "job 27")
            .replace("job=26", "job=27"),
        r#"{"job":27,"backgrounded":true,"timeoutSecs":600,"afterMs":60000}"#,
    );
    // The `wait` tool on a job, held: the same step a `bash` wait draws.
    let held = r#"{"on":"job","hold":240}"#;
    said(&mut s, &assistant(&call("c4", "wait", held), 0, "0"));
    s.at(ASKED + 171_000)
        .event(&format!(
            r#"{{"type":"tool_execution_start","toolCallId":"c4","toolName":"wait","args":{held}}}"#
        ))
        .at(ASKED + 183_000);
}

/// The line Yi ends a stopped turn with: the thread is idle.
#[cfg(test)]
pub(crate) fn idle() -> String {
    update(r#""sessionUpdate":"state_update","state":"idle","stopReason":"cancelled""#)
}

/// A scrubbed real session whose assistant entry opens with a 2,954-character thought.
const THOUGHT: &str =
    include_str!("../../../../../../crates/tui/tests/fixtures/sessions/01a0d6e4.jsonl");

/// That session's long-thought answer, stepped in as Yi streams a message.
pub(crate) fn thought(hub: &mut Hub) {
    let entry = THOUGHT
        .lines()
        .find(|line| line.contains("The unwraps: 53 in runtime/src"));
    let message = entry
        .and_then(|line| line.split_once(r#""message":"#))
        .and_then(|(_, rest)| rest.rsplit_once(r#","parentId""#))
        .map_or("{}", |(message, _)| message);
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{message}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
}

/// That session's long thought while it is still reasoned: started, its words streamed over
/// twelve seconds, and nothing after it yet.
pub(crate) fn thinking(hub: &mut Hub) {
    reasoned(hub, false);
}

/// [`thinking`] once the first words of the answer follow the thought.
#[cfg(test)]
pub(crate) fn thinking_over(hub: &mut Hub) {
    reasoned(hub, true);
}

fn reasoned(hub: &mut Hub, answered: bool) {
    let entry = THOUGHT
        .lines()
        .find(|line| line.contains("The unwraps: 53 in runtime/src"))
        .and_then(|line| line.split_once(r#""thinking":""#))
        .and_then(|(_, rest)| rest.split_once(r#"","thinkingSignature""#));
    let words = format!(r#""{}""#, entry.map_or("", |(words, _)| words));
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    let part =
        |event: &str| format!(r#"{{"type":"message_update","assistantMessageEvent":{event}}}"#);
    let empty = assistant("", 1, "0");
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{empty}}}"#))
        .event(&part(r#"{"type":"thinking_start","contentIndex":0}"#))
        .at(ASKED.saturating_add(12_000))
        .event(&part(&format!(
            r#"{{"type":"thinking_delta","contentIndex":0,"delta":{words}}}"#
        )));
    if answered {
        s.event(&part(r#"{"type":"text_start","contentIndex":1}"#))
            .event(&part(
                r#"{"type":"text_delta","contentIndex":1,"delta":"There are 53."}"#,
            ));
    }
}

/// [`thought`] with its turn ended and a second turn after it, so the thought is in a kept turn.
#[cfg(test)]
pub(crate) fn thought_earlier(hub: &mut Hub) {
    let long = "The unwraps sit in three crates. ".repeat(8);
    let thinking = format!(
        r#"{{"type":"thinking","thinking":"{long}Write the answer now, mark todos done."}}"#
    );
    let message = assistant(&thinking, 1, "0");
    let first = user(&quote("Count the unwraps."));
    let asked = user(&quote("Did you finish?"));
    let said = assistant(r#"{"type":"text","text":"Yes."}"#, 1, "0");
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{first}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{first}}}"#))
        .event(&format!(r#"{{"type":"message_start","message":{message}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#))
        .event(r#"{"type":"agent_end","messages":[]}"#)
        .at(ASKED.saturating_add(40_000))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_start","message":{said}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{said}}}"#))
        .event(r#"{"type":"agent_end","messages":[]}"#);
}

/// [`thought`] with the thought opened in place.
pub(crate) fn thought_open(hub: &mut Hub) {
    thought(hub);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.steps = vec![CallId::new("thought.0.0")];
    }
}

/// [`mockup`] with `/p` written in the composer: the `/` menu lists the verbs it starts.
pub(crate) fn slash_menu(hub: &mut Hub) {
    drafted(hub, "/p");
}

/// [`mockup`] with `:th` written in the composer: the emoji list shows the names it starts.
pub(crate) fn emoji_list(hub: &mut Hub) {
    drafted(hub, "ship it :th");
}

/// [`mockup`] with its turn over and the next prompt Yi offers greyed in the empty composer.
pub(crate) fn suggested(hub: &mut Hub) {
    mockup(hub);
    let id = yd_core::ids::ThreadId::new(THREAD);
    if let Some(thread) = hub.model.wire.threads.get_mut(&id) {
        thread.suggestion = yd_core::reduce::threads::Suggestion::Showing(
            "Run the upload tests to check the 429 path".to_owned(),
        );
    }
}

/// [`mockup`] with its turn over and the recap Yi writes after five quiet minutes.
pub(crate) fn recapped(hub: &mut Hub) {
    mockup(hub);
    let id = yd_core::ids::ThreadId::new(THREAD);
    if let Some(thread) = hub.model.wire.threads.get_mut(&id) {
        thread.recap = Some(yd_core::reduce::step::recap::Recap {
            at: yd_core::ids::Millis(u64::MAX),
            summary: "The upload client retries a 429 three times, then gives up. The unit tests \
                pass; it has not been run against the real server."
                .to_owned(),
            next: Some("Run the upload tests against staging.".to_owned()),
        });
    }
}

/// [`mockup`] on a thread with a rewriter model, a draft written: the control under the box.
pub(crate) fn rewrite(hub: &mut Hub) {
    drafted(hub, "add a retry to the upload test");
    let id = yd_core::ids::ThreadId::new(THREAD);
    if let Some(thread) = hub.model.wire.threads.get_mut(&id) {
        thread.rewriter = Some(yd_core::reduce::threads::RewriteLength::Medium);
    }
}

/// [`mockup`] with `words` written in the composer.
pub(crate) fn drafted(hub: &mut Hub, words: &str) {
    mockup(hub);
    if let Some(draft) = hub
        .panes
        .get_mut::<crate::chat::composer::Draft>(Some(SCENE_PANE))
    {
        draft.0.replace_text(words.to_owned());
    }
}

/// [`mockup`] after one Esc in its running turn: the composer says a second stops it.
pub(crate) fn esc_once(hub: &mut Hub) {
    mockup(hub);
    let id = yd_core::ids::ThreadId::new(THREAD);
    let thread = hub.model.wire.threads.get(&id);
    let turn = thread.map(|thread| thread.transcript.turns().len());
    if let Some(kept) = hub
        .panes
        .get_mut::<crate::chat::composer::Stopping>(Some(SCENE_PANE))
    {
        kept.0 = turn;
    }
}

/// A reply with every Markdown mark a model writes: four heading levels, a bold line over its
/// section, nested lists, a quote, a table and code.
pub(crate) fn page(hub: &mut Hub) {
    long(hub, 0);
    let mut s = Script {
        model: &mut hub.model,
        seq: 12,
    };
    let asked = user(&quote("What changed?"));
    let words = quote(include_str!("page.md"));
    let said = assistant(
        &format!(r#"{{"type":"text","text":{words}}}"#),
        4,
        "0.00001",
    );
    s.at(TURN_ONE);
    for message in [asked, said] {
        s.event(&format!(
            r#"{{"type":"message_start","message":{message}}}"#
        ))
        .event(&format!(r#"{{"type":"message_end","message":{message}}}"#));
    }
}
