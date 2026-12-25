//! A server's side of a search, with no server: a scene and a test answer the app's real asks
//! with what a real one was recorded saying, so what they show is the reducer's own state.

use serde_json::Value;
use yi_types::edits::EDITS_METHOD;
use yi_types::search::SEARCH_METHOD;

use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

const SEARCH: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/search-v1.jsonl");
const EDITS: &str =
    include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/edits-v1.jsonl");

/// The recorded answer to the ask named `id`, as a line for the ask `asked`.
fn recorded(of: &str, id: &str, asked: &Value) -> Option<Value> {
    let lines = of
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok());
    let mut lines = lines.filter(|line: &Value| line["id"] == id && line.get("method").is_none());
    let mut line = lines.next()?;
    line["id"] = asked.clone();
    Some(line)
}

/// What the server says to one ask: a page, the refusal of a broken pattern, or what a replace
/// and its undo came to. `replaced` leaves the one line that was not.
fn says(asked: &Value, replaced: bool) -> Option<Value> {
    let (id, params) = (&asked["id"], &asked["params"]);
    match asked["method"].as_str()? {
        SEARCH_METHOD if params["regex"] == true => recorded(SEARCH, "pattern", id),
        SEARCH_METHOD => {
            let mut line = recorded(SEARCH, "search", id)?;
            line["result"]["ms"] = 40.into();
            if let Some(files) = line["result"]["files"].as_array_mut().filter(|_| replaced) {
                files.retain(|file| file["path"] == "README.md");
            }
            if params.get("replace").is_none() {
                bare(&mut line);
            }
            Some(line)
        }
        EDITS_METHOD if params.get("keep").is_some() => recorded(EDITS, "apply", id),
        EDITS_METHOD => recorded(EDITS, "undo", id),
        _ => None,
    }
}

/// Takes what each match would become out of `value`.
fn bare(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("put");
            fields.values_mut().for_each(bare);
        }
        Value::Array(all) => all.iter_mut().for_each(bare),
        _ => {}
    }
}

/// Answers every search and edit among `effects`, and what those answers ask for.
pub fn answer(model: &mut Model, effects: Vec<Effect>) {
    answer_by(model, effects, &|model, asked| {
        let all = &model.wire.searches.of;
        says(asked, all.values().any(|search| search.finder.can_undo()))
    });
}

/// [`answer`] with one body, a `"result"` or an `"error"`, for every search.
pub fn answer_with(model: &mut Model, effects: Vec<Effect>, body: &str) {
    answer_by(model, effects, &|_, asked| {
        let mut line: Value = serde_json::from_str(body).ok()?;
        line["id"] = asked["id"].clone();
        (asked["method"] == SEARCH_METHOD).then_some(line)
    });
}

/// [`answer`] by a server where `path` was written since: its text has another hash.
pub fn answer_moved(model: &mut Model, effects: Vec<Effect>, path: &str) {
    answer_by(model, effects, &|_, asked| {
        let mut line = says(asked, false)?;
        let files = line["result"]["files"].as_array_mut()?;
        for file in files.iter_mut().filter(|file| file["path"] == path) {
            file["hash"] = "moved".into();
        }
        Some(line)
    });
}

type Says<'a> = &'a dyn Fn(&Model, &Value) -> Option<Value>;

fn answer_by(model: &mut Model, mut effects: Vec<Effect>, says: Says<'_>) {
    while !effects.is_empty() {
        let mut next = Vec::new();
        for effect in effects {
            let Effect::Wire(request) = effect else {
                continue;
            };
            let asked = serde_json::from_str::<Value>(&request.line).ok();
            if let Some(line) = asked.and_then(|asked| says(model, &asked)) {
                next.extend(step(model, Msg::Wire(WireEvent::Line(line.to_string()))));
            }
        }
        effects = next;
    }
}
