//! The daemon's half of a run's end record: which attached client asked for it, and the idle
//! update every other client reads instead, as it was before records existed (#2460).

use std::collections::HashSet;

use serde_json::{Value, json};

use super::{ClientId, SessionEntry};

impl super::Supervisor {
    pub(super) fn turn_asks(
        &self,
        client: ClientId,
        resumed: Option<&String>,
        frame: &mut Value,
    ) -> (Option<bool>, Option<String>) {
        let opens = matches!(
            frame["method"].as_str(),
            Some("session/new" | "session/resume")
        );
        let turns = opens.then(|| frame.pointer("/params/_meta/yi/turns") == Some(&json!(true)));
        // The worker keeps one opt-in per session: it stays on while any client wants it.
        let others = resumed
            .and_then(|id| self.sessions.get(id))
            .is_some_and(|entry| entry.turns.iter().any(|other| *other != client));
        if others && turns == Some(false) {
            ask_turns(frame);
        }
        let schema = (frame["method"] == "session/prompt"
            && frame
                .pointer("/params/_meta/yi/schema")
                .is_some_and(|s| !s.is_null()))
        .then(|| frame.pointer("/params/sessionId").and_then(Value::as_str))
        .flatten()
        .map(str::to_owned);
        (turns, schema)
    }

    pub(super) fn schema_taken(&mut self, frame: &Value, asked: Option<String>, client: ClientId) {
        if let Some(id) = frame.pointer("/result/messageId").and_then(Value::as_str)
            && let Some(entry) = asked.and_then(|session| self.sessions.get_mut(&session))
        {
            schema(entry, id, client);
        }
    }
}

/// Invariant: a check runs on the host outside the permission gate, with the authority of
/// whoever launched the worker, so only a private `yi acp`'s own launcher may name one.
const CHECK_REFUSED: &str = "_meta.yi.check: a daemon session runs no client's check, which would run with the daemon's authority and outside its permission gate; open a private session (`yi acp`) for a checked prompt";

impl super::Supervisor {
    pub(super) fn refusal(&self, root: &str, frame: &Value) -> Option<(i64, String)> {
        let check = frame.pointer("/params/_meta/yi/check");
        if frame["method"] == "session/prompt" && check.is_some_and(|check| !check.is_null()) {
            return Some((-32602, CHECK_REFUSED.to_owned()));
        }
        (self.swap_refusal(root)).map(|refused| (yi_types::search::BUSY, refused))
    }
}

/// A client's `turns` from its own `session/new` or `session/resume`, once the worker took it.
pub(super) fn opt_in(entry: &mut SessionEntry, client: Option<ClientId>, turns: Option<bool>) {
    match (client, turns) {
        (Some(client), Some(true)) => entry.turns.insert(client),
        (Some(client), Some(false)) => entry.turns.remove(&client),
        _ => false,
    };
}

/// A client's close or delete of the session ends every record it asked for there.
pub(super) fn closing(entry: &mut SessionEntry, client: ClientId, method: &str) {
    if matches!(method, "session/close" | "session/delete") {
        forget(entry, client);
    }
}

pub(super) fn forget(entry: &mut SessionEntry, client: ClientId) {
    entry.turns.remove(&client);
    entry.schemas.retain(|(_, asker)| *asker != client);
}

/// A fuse, not a limit a client meets: a run's record or its prompt's drop ends each entry.
const SCHEMAS_PER_CLIENT: usize = 64;

/// A schema prompt the worker took: its run's record goes to `client`.
pub(super) fn schema(entry: &mut SessionEntry, id: &str, client: ClientId) {
    let own = |(_, asker): &&(String, ClientId)| *asker == client;
    if entry.schemas.iter().filter(own).count() >= SCHEMAS_PER_CLIENT
        && let Some(oldest) = entry.schemas.iter().position(|row| own(&row))
    {
        entry.schemas.remove(oldest);
    }
    entry.schemas.push_back((id.to_owned(), client));
}

fn take(entry: &mut SessionEntry, id: &str) -> Option<ClientId> {
    let at = entry.schemas.iter().position(|(held, _)| held == id)?;
    entry.schemas.remove(at).map(|(_, client)| client)
}

/// A queued prompt that will never run takes no record: a schema's entry ends with it.
pub(super) fn dropped(entry: &mut SessionEntry, frame: &Value) {
    let update = frame.pointer("/params/update");
    if update.and_then(|update| update.get("sessionUpdate")) == Some(&json!("_yi/prompt_dropped"))
        && let Some(id) = update.and_then(|update| update["messageId"].as_str())
    {
        take(entry, id);
    }
}

/// Who reads `frame`'s record: every standing opt-in, and the client of a schema prompt its run
/// took, for that run alone.
pub(super) fn readers(entry: &mut SessionEntry, frame: &Value) -> HashSet<ClientId> {
    let mut readers = entry.turns.clone();
    let ids = frame.pointer("/params/update/_meta/yi/turn/messageIds");
    for id in ids.and_then(Value::as_array).into_iter().flatten() {
        readers.extend(id.as_str().and_then(|id| take(entry, id)));
    }
    readers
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
