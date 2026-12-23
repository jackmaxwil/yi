//! A turn of six kernel cells, each after the thought that led to it, as an iPhone's chat had
//! them on 2026-12-22: still going, answered, with a cell that failed, and opened.

use yd_core::ids::Millis;
use yd_core::msg::{Msg, step};
use yd_core::reduce::turns::CallId;
use yd_core::wire::replay::play_line;
use yd_ui::pane::SCENE_PANE;
use yd_ui::win::Hub;

use super::{ASKED, Script, THREAD, assistant, call, quote, recv, update, user};
use crate::chat::pane::{Chat, View};

/// The first cell's run, which a press opens: it starts at the second message's first block.
pub(crate) const RUN: &str = "work.1.0";

/// What each cell was for, its code, what it printed and how long it ran.
const CELLS: [(&str, &str, &str, u64); 6] = [
    (
        "Read the upload route and its callers first.",
        "import json, re\n\nsrc = open('src/routes/upload.rs').read()\nprint(src[:400])",
        "pub async fn upload(req: Request) -> Response {",
        400,
    ),
    (
        "Count how many requests one key sends in a minute.",
        "# the access log, one row a request\nrows = [json.loads(l) for l in open('access.log')]\nlen(rows)",
        "18204",
        6_200,
    ),
    (
        "The limiter should share the token bucket the API already has.",
        "print(open('src/middleware/bucket.rs').read())",
        "pub struct Bucket { rate: u32, burst: u32 }",
        300,
    ),
    (
        "Try the bucket at sixty a minute against the log.",
        "from collections import Counter\nover = Counter(r['key'] for r in rows)\nover.most_common(3)",
        "[('k_19', 412), ('k_02', 88), ('k_77', 61)]",
        2_100,
    ),
    (
        "Only one key passes the limit, so sixty is safe.",
        "sum(n > 60 for n in over.values())",
        "3",
        100,
    ),
    (
        "Run the suite with the limiter in place.",
        "!cargo test -p atlas-api upload",
        "test result: ok. 41 passed",
        12_000,
    ),
];

/// The step of [`CELLS`] that raises in [`failed`].
const RAISES: usize = 3;

/// The turn's prompt and `count` cells, [`CELLS`] over again past the sixth, the last left running unless `ends`, cell `raises` failing.
fn cells(s: &mut Script, count: usize, ends: bool, raises: Option<usize>) {
    let asked = user(&quote("Rate-limit the upload endpoint"));
    s.at(ASKED)
        .line(&recv(
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
        ))
        .line(r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"~/atlas-api","mcpServers":[]}}}"#)
        .line(&recv(&format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"{THREAD}","configOptions":[]}}}}"#
        )))
        .event(r#"{"type":"agent_start"}"#)
        .event(&format!(r#"{{"type":"message_start","message":{asked}}}"#))
        .event(&format!(r#"{{"type":"message_end","message":{asked}}}"#));
    let mut at = ASKED + 1_000;
    for (n, (why, code, printed, took)) in CELLS.into_iter().cycle().take(count).enumerate() {
        let (id, args) = (format!("w{n}"), format!(r#"{{"code":{}}}"#, quote(code)));
        let thought = format!(r#"{{"type":"thinking","thinking":{}}}"#, quote(why));
        let said = format!("{thought},{}", call(&id, "ipython", &args));
        let said = assistant(&said, 40, "0");
        s.at(at)
            .event(&format!(r#"{{"type":"message_start","message":{said}}}"#))
            .event(&format!(r#"{{"type":"message_end","message":{said}}}"#));
        let last = n + 1 == count;
        if last && !ends {
            s.event(&format!(
                r#"{{"type":"tool_execution_start","toolCallId":"{id}","toolName":"ipython","args":{args}}}"#
            ));
            return;
        }
        let failed = raises == Some(n);
        let printed = if failed { "KeyError: 'key'" } else { printed };
        s.event(&format!(
            r#"{{"type":"tool_execution_start","toolCallId":"{id}","toolName":"ipython","args":{args}}}"#
        ))
        .at(at.saturating_add(took))
        .event(&format!(
            r#"{{"type":"tool_execution_end","toolCallId":"{id}","toolName":"ipython","result":{{"content":[{{"type":"text","text":{}}}],"details":{{}}}},"isError":{failed}}}"#,
            quote(printed)
        ));
        at = at.saturating_add(took).saturating_add(2_000);
    }
}

fn told(hub: &mut Hub, count: usize, ends: bool, raises: Option<usize>) {
    let mut s = Script {
        model: &mut hub.model,
        seq: 0,
    };
    cells(&mut s, count, ends, raises);
    if ends {
        let words = "Uploads are now limited to **sixty a minute** for each key. Three keys pass \
                     that today, and `k_19` is the only one far over it.";
        let said = format!(r#"{{"type":"text","text":{}}}"#, quote(words));
        let said = assistant(&said, 60, "0");
        s.event(&format!(r#"{{"type":"message_start","message":{said}}}"#))
            .event(&format!(r#"{{"type":"message_end","message":{said}}}"#))
            .event(r#"{"type":"agent_end","messages":[]}"#);
    }
    View::Collapsed.first(hub);
}

/// Five cells done and the sixth running for four seconds: the orb says what it is for.
pub(crate) fn going(hub: &mut Hub) {
    told(hub, CELLS.len(), false, None);
    let running = update(r#""sessionUpdate":"state_update","state":"running""#);
    let _ = play_line(&mut hub.model, &running);
    let now = hub.model.now.0.saturating_add(4_000);
    step(&mut hub.model, Msg::Tick(Millis(now)));
}

/// The turn answered: one line for its six cells over the answer.
pub(crate) fn done(hub: &mut Hub) {
    told(hub, CELLS.len(), true, None);
}

/// More cells than a turn draws messages of.
#[cfg(test)]
pub(crate) const MANY: usize = 230;

#[cfg(test)]
pub(crate) fn many(hub: &mut Hub) {
    told(hub, MANY, true, None);
}

/// [`done`] with one cell raised.
pub(crate) fn failed(hub: &mut Hub) {
    told(hub, CELLS.len(), true, Some(RAISES));
}

/// [`failed`] with the run opened to its steps.
pub(crate) fn open(hub: &mut Hub) {
    failed(hub);
    opened(hub, RUN);
}

fn opened(hub: &mut Hub, id: &str) {
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.steps = vec![CallId::new(id)];
    }
}

/// [`failed`] in the view that keeps a row a step, the third cell's opened.
pub(crate) fn rows(hub: &mut Hub) {
    failed(hub);
    View::Compact.first(hub);
    opened(hub, "w2");
}
