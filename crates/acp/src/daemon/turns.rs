//! The daemon's half of a run's end record: which attached client asked for it, and the idle
//! update every other client reads instead, as it was before records existed (#2460).

use serde_json::{Value, json};

use super::{ClientId, SessionEntry};

/// A client's `turns` from its own `session/new` or `session/resume`, once the worker took it.
pub(super) fn opt_in(entry: &mut SessionEntry, client: Option<ClientId>, turns: Option<bool>) {
    match (client, turns) {
        (Some(client), Some(true)) => entry.turns.insert(client),
        (Some(client), Some(false)) => entry.turns.remove(&client),
        _ => false,
    };
}

pub(super) fn ask_turns(frame: &mut Value) {
    if let Some(params) = frame.get_mut("params").and_then(Value::as_object_mut) {
        let meta = params.entry("_meta").or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            let yi = meta.entry("yi").or_insert_with(|| json!({}));
            if let Some(yi) = yi.as_object_mut() {
                yi.insert("turns".to_owned(), json!(true));
            }
        }
    }
}

/// The frame as a client that asked for no turn record reads it: the record and the `_meta` it
/// alone filled removed, the rest in its own key order, so its bytes are the ones it got before.
pub(super) fn without_turn(frame: &Value) -> Option<Value> {
    frame.pointer("/params/update/_meta/yi/turn")?;
    let mut bare = frame.clone();
    let update = bare.pointer_mut("/params/update")?.as_object_mut()?;
    let meta = update.get_mut("_meta")?.as_object_mut()?;
    let yi = meta.get_mut("yi")?.as_object_mut()?;
    yi.shift_remove("turn");
    if yi.is_empty() {
        meta.shift_remove("yi");
    }
    if meta.is_empty() {
        update.shift_remove("_meta");
    }
    Some(bare)
}
