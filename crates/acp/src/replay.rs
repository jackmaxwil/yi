//! Resume replay in frames a reader can hold, and rows naming request parts the agent ignores.

use std::collections::HashSet;

use agent_client_protocol_schema::v2 as acp;
use serde_json::Value;
use yi_runtime::session_store::{
    BranchBounds, EntryOrder, EntryQuery, SharedSession, lock_session,
};
use yi_types::entry::Entry;
use yi_types::subagent::ChildId;

use crate::forward::session_name;
use crate::update::{
    IdMap, ReplayFrame, notice, replay_update, replay_updates, update_notification,
};
use crate::{AcpState, INTERNAL_ERROR};

pub const REPLAY_CHUNK: usize = 512;
/// Incident: 512 entries of 64 KiB tool output made one 33 MB frame, past the console's 32 MiB
/// reader cap, so a resume of that session dropped the link and re-dialed into the same frame.
pub const REPLAY_BYTES: usize = 8 * 1024 * 1024;

/// Splits at [`REPLAY_CHUNK`] entries or [`REPLAY_BYTES`] serialized, whichever comes first. An
/// entry is never split, and an empty tail is one empty frame, which still carries the leaf.
pub fn frames(entries: &[Entry]) -> Vec<&[Entry]> {
    let mut frames = Vec::new();
    let (mut start, mut bytes) = (0_usize, 0_usize);
    for (index, entry) in entries.iter().enumerate() {
        let size = serde_json::to_vec(entry).map_or(0, |bytes| bytes.len());
        let over = bytes.saturating_add(size) > REPLAY_BYTES;
        if index > start && (index.saturating_sub(start) == REPLAY_CHUNK || over) {
            frames.push(entries.get(start..index).unwrap_or_default());
            (start, bytes) = (index, 0);
        }
        bytes = bytes.saturating_add(size);
    }
    if start < entries.len() || frames.is_empty() {
        frames.push(entries.get(start..).unwrap_or_default());
    }
    frames
}

/// The store offset after `entry_id` and the ids of the active branch's entries past it, the
/// branch the live commits carry; an id off that branch is refused by name.
pub(crate) fn branch_after(
    store: &SharedSession,
    entry_id: &str,
) -> Result<(u64, HashSet<String>), (i64, String)> {
    let query = EntryQuery {
        order: EntryOrder::OldestFirst,
        ..EntryQuery::default()
    };
    let session = lock_session(store);
    let branch = (session.find_entries_on_branch("main", &query, &BranchBounds::default()))
        .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
    let at = (branch.iter().position(|entry| entry.id() == entry_id)).ok_or_else(|| {
        let why = format!("replayAfter: this session's active branch holds no entry {entry_id}");
        (crate::INVALID_PARAMS, why)
    })?;
    let all =
        (session.find_entries(&query)).map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
    let from = all
        .iter()
        .position(|entry| entry.id() == entry_id)
        .map_or(0, |at| at.saturating_add(1));
    let keep = (branch.iter().skip(at.saturating_add(1)))
        .map(|entry| entry.id().to_owned())
        .collect();
    Ok((u64::try_from(from).unwrap_or(u64::MAX), keep))
}

/// The model reads text, resource links and images it accepts; every other block gets a row
/// saying it was cut. Images come back as `(mime_type, base64 data)`.
pub(crate) fn prompt_parts(params: &Value) -> (String, Vec<(String, String)>) {
    let blocks: &[Value] = params
        .get("prompt")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let mut text = String::new();
    let mut dropped = Vec::new();
    let mut images = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let field = |key| block.get(key).and_then(Value::as_str);
        if field("type") == Some("image") {
            match image_block(&field("mimeType"), &field("data")) {
                Ok(image) => images.push(image),
                Err(reason) => dropped.push((index, "image", reason)),
            }
            continue;
        }
        match (field("type"), field("text"), field("uri")) {
            (Some("text"), Some(part), _) => {
                // Incident: two text blocks were stored as "Only for this sessionReply with…".
                if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push('\n');
                }
                text.push_str(part);
            }
            (Some("resource_link"), _, Some(uri)) => {
                if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(uri);
            }
            (Some("text"), None, _) => dropped.push((index, "text", "it has no text field".to_owned())),
            (Some("resource_link"), _, None) => {
                dropped.push((index, "resource_link", "it has no uri field".to_owned()));
            }
            (kind, _, _) => dropped.push((
                index,
                kind.unwrap_or("untyped"),
                "this agent reads text, resource_link and image blocks; send the file as a resource_link".to_owned(),
            )),
        }
    }
    for (index, kind, reason) in dropped {
        let (position, total) = (index.saturating_add(1), blocks.len());
        text.push_str(&format!(
            "\n[…] prompt block {position} of {total} ({kind}) was dropped: {reason}"
        ));
    }
    (text, images)
}

fn image_block(mime_type: &Option<&str>, data: &Option<&str>) -> Result<(String, String), String> {
    let (Some(mime_type), Some(data)) = (mime_type, data) else {
        return Err("it has no mimeType or data field".to_owned());
    };
    match yi_types::image::image_defect(mime_type, data) {
        Some(defect) => Err(format!("the image {defect}")),
        None => Ok(((*mime_type).to_owned(), (*data).to_owned())),
    }
}

impl AcpState {
    /// A replay frame, tagged during a resume with the id of the request that asked for it: its
    /// `_meta` leads `update`, so a relay reads the tag without parsing the entries after it.
    fn replayed(&self, session_id: &str, update: acp::SessionUpdate) -> Value {
        let mut frame = update_notification(session_id, update);
        let Some(to) = &self.replay_to else {
            return frame;
        };
        let update = frame.pointer_mut("/params/update").map(Value::take);
        let mut meta = yi_types::acp::AcpMeta::default();
        meta.yi.replay_to = Some(to.clone());
        let params = serde_json::json!({
            "sessionId": session_id,
            "_meta": crate::meta_map(&meta),
            "update": update.unwrap_or_default(),
        });
        if let Some(slot) = frame.get_mut("params") {
            *slot = params;
        }
        frame
    }

    /// A session opens with the worker's own notice, then one for any `mcpServers` it does not attach.
    pub(crate) fn emit_start_notices(&self, session_id: &str, params: &Value) {
        if let Some(text) = (self.notice)() {
            (self.sink)(&update_notification(session_id, notice(text)));
        }
        let asked = params
            .get("mcpServers")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if asked == 0 {
            return;
        }
        let text = format!(
            "[…] 0 of {asked} mcpServers attached: this agent does not take MCP servers over \
             ACP; set mcp.enabled in ~/.yi/config.json and list them in ~/.yi/mcp.json"
        );
        (self.sink)(&update_notification(session_id, notice(text)));
    }

    pub(crate) fn emit_replay(
        &self,
        session_id: &str,
        from: u64,
        child: Option<&ChildId>,
    ) -> Result<(), (i64, String)> {
        let Some(handle) = self.sessions.get(session_id) else {
            return Ok(());
        };
        let Some(store) = handle.session.store() else {
            return Ok(());
        };
        let context_window = handle.session.model().context_window;
        self.emit_replay_from(session_id, &store, from, context_window, child)
            .map(|_| ())
    }

    pub(crate) fn emit_replay_from(
        &self,
        session_id: &str,
        store: &SharedSession,
        from: u64,
        context_window: u64,
        child: Option<&ChildId>,
    ) -> Result<u64, (i64, String)> {
        self.emit_replay_kept(session_id, store, from, None, context_window, child)
    }

    /// [`AcpState::emit_replay_from`], each frame's entries narrowed to `keep` when given: the
    /// offsets stay the store's, so `replayedTo` is still the next resume's `replayFrom`.
    pub(crate) fn emit_replay_kept(
        &self,
        session_id: &str,
        store: &SharedSession,
        from: u64,
        keep: Option<&HashSet<String>>,
        context_window: u64,
        child: Option<&ChildId>,
    ) -> Result<u64, (i64, String)> {
        let mut span = yi_types::trace::span("acp.emit_replay");
        let (entries, leaf, goal, stats) = {
            let session = lock_session(store);
            let entries = session
                .find_entries(&EntryQuery {
                    order: EntryOrder::OldestFirst,
                    ..EntryQuery::default()
                })
                .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
            let leaf = session.leaf_id("main").ok().flatten();
            (entries, leaf, session.goal(), session.stats())
        };
        let stats = child.is_none().then_some(&stats);
        let todos = yi_runtime::todo::latest_record(store).map(|record| record.list);
        let name = session_name(store);
        let total = u64::try_from(entries.len()).unwrap_or(u64::MAX);
        let skip = usize::try_from(from.min(total)).unwrap_or(usize::MAX);
        let tail = entries.get(skip..).unwrap_or_default();
        let mut sent = from.min(total);
        span.set("entries", tail.len());
        let mut chunks = frames(tail).into_iter().peekable();
        while let Some(chunk) = chunks.next() {
            let chunk_from = sent;
            sent = sent.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
            let last = chunks.peek().is_none();
            let kept: Vec<Entry>;
            let chunk = match keep {
                Some(keep) => {
                    kept = (chunk.iter())
                        .filter(|entry| keep.contains(entry.id()))
                        .cloned()
                        .collect();
                    kept.as_slice()
                }
                None => chunk,
            };
            let frame = ReplayFrame {
                entries: chunk,
                from: chunk_from,
                replayed_to: sent,
                last,
                leaf: leaf.as_deref(),
                name: name.as_deref(),
                goal: goal.as_ref(),
                todos: todos.as_ref(),
                context_window,
                child,
                stats,
            };
            (self.sink)(&self.replayed(session_id, replay_update(&frame)));
        }
        Ok(total)
    }

    /// Design §17.2: the stored branch replayed as `session/update`s. `from` skips entries the
    /// client holds (valid only if it saw nothing since); returns the next `replayedTo`.
    pub(crate) fn replay(
        &self,
        session_id: &str,
        store: &SharedSession,
        from: u64,
        context_window: u64,
    ) -> Result<u64, (i64, String)> {
        let mut span = yi_types::trace::span("acp.replay_updates");
        let entries = lock_session(store)
            .find_entries(&EntryQuery {
                order: EntryOrder::OldestFirst,
                ..EntryQuery::default()
            })
            .map_err(|error| (INTERNAL_ERROR, error.to_string()))?;
        let total = u64::try_from(entries.len()).unwrap_or(u64::MAX);
        let skip = usize::try_from(from.min(total)).unwrap_or(usize::MAX);
        let tail = entries.get(skip..).unwrap_or_default();
        let mut ids = IdMap::new(context_window);
        let mut frames = 0_u64;
        for updated in replay_updates(tail, &mut ids) {
            frames = frames.saturating_add(1);
            (self.sink)(&self.replayed(session_id, updated));
        }
        span.set("entries", tail.len());
        span.set("frames", frames);
        Ok(total)
    }
}
