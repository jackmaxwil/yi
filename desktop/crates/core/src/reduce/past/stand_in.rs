//! A server's side of a timeline, with no server: a scene and a test answer the app's real asks
//! with what the built server answered to the same asks, as recorded.

use serde_json::{Value, json};

use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

/// The file as it stood when the exchange was recorded.
pub const TEXT: &str = "// mine\nfn limit(n: u32) {\n    // 日本\n    take(n)\n}\n";
const HISTORY: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/history-v1.jsonl");
/// The list, and its newest change, of a file a commit renamed.
pub const RENAMED: &str = include_str!(
    "../../../../../../crates/types/tests/fixtures/acp/methods/history-renamed-v1.jsonl"
);
const WHY: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/why-v2.jsonl");

/// The recorded answer to the recorded ask `asked` is, whichever session and file it names.
pub fn answer(asked: &Value) -> Option<Value> {
    from(HISTORY, asked)
}

fn from(history: &str, asked: &Value) -> Option<Value> {
    if asked["method"] == "_yi/why" {
        return why(&asked["params"]["lines"]);
    }
    let same = |theirs: &Value, field: &str| match (&theirs[field], &asked["params"][field]) {
        // The file as it is now is named by its path.
        (Value::String(theirs), Value::String(ours)) => {
            theirs == ours || theirs.starts_with("local://") && ours.starts_with("local://")
        }
        (theirs, ours) => theirs == ours,
    };
    let fields = ["do", "after", "was", "now", "version"];
    let mut lines = history
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    lines.find(|line| {
        let params = &line["params"];
        line["method"] == asked["method"] && fields.iter().all(|field| same(params, field))
    })?;
    lines.next()
}

/// The recorded answer about three lines, cut to the ones asked about.
fn why(lines: &Value) -> Option<Value> {
    let mut told: Value = serde_json::from_str(WHY.lines().nth(1)?).ok()?;
    let answers = told["result"]["answers"].as_array_mut()?;
    answers.retain(|answer| {
        let mut asked = lines.as_array().into_iter().flatten();
        asked.any(|line| *line == answer["line"])
    });
    Some(told)
}

/// Answers every timeline ask among `effects`, and what those answers ask for; the rest are
/// handed back.
pub fn answers(model: &mut Model, effects: Vec<Effect>) -> Vec<Effect> {
    answers_from(HISTORY, model, effects)
}

/// [`answers`] out of another recorded exchange.
pub fn answers_from(history: &str, model: &mut Model, mut effects: Vec<Effect>) -> Vec<Effect> {
    let mut rest = Vec::new();
    while !effects.is_empty() {
        let mut next = Vec::new();
        for effect in effects {
            let asked = match &effect {
                Effect::Wire(request) => serde_json::from_str::<Value>(&request.line).ok(),
                _ => None,
            };
            let told = asked.as_ref().and_then(|asked| from(history, asked));
            let (Some(asked), Some(mut told)) = (asked, told) else {
                rest.push(effect);
                continue;
            };
            told["id"] = asked["id"].clone();
            let line = Msg::Wire(WireEvent::Line(told.to_string()));
            next.extend(step(model, line));
        }
        effects = next;
    }
    rest
}

/// The answer an older server gives to an ask it has no word for.
pub fn unknown(asked: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": asked["id"], "error": {"code": -32601, "message": "unknown method"}})
}
