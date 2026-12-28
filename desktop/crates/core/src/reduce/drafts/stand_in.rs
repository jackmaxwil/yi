//! A server's side of one draft, with no server: a scene and a test answer the app's real asks
//! with it, so what they show is the reducer's own state.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use yi_types::draft::hash;
use yi_types::settle::{
    Hunk, Piece, SETTLE_METHOD, SettleAsk, SettleParams, SettleResult, Whole, left, merged, pick,
    text_of, typed,
};

use super::DraftId;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

/// The question about code `effect` sends: `hover 20:30 src/a.rs`.
pub fn code_ask(effect: &Effect) -> Option<String> {
    let Effect::Wire(request) = effect else {
        return None;
    };
    let asked: Value = serde_json::from_str(&request.line).ok()?;
    (asked["method"] == "_yi/lsp").then(|| named(&asked["params"]))
}

fn named(ask: &Value) -> String {
    let word = |field: &str| ask[field].as_str().unwrap_or_default().to_owned();
    let at = match (&ask["line"], &ask["col"]) {
        (Value::Number(line), Value::Number(col)) => format!(" {line}:{col}"),
        _ => String::new(),
    };
    let said = format!("{}{at} {}", word("operation"), word("path"));
    said.trim_end().to_owned()
}

/// The server's side of one file: what it holds for the person, and the file.
#[derive(Debug, Clone, Default)]
pub struct Host {
    /// The path under the session's folder, and that session.
    path: String,
    thread: String,
    pub text: String,
    pub was: String,
    pub base: String,
    pub disk: String,
    pub read_only: Option<String>,
    /// The clashes being settled.
    pieces: Option<Vec<Piece>>,
    /// The file the pieces were merged with.
    over: String,
    /// The person's text as the clashes were first asked for.
    yours: String,
    /// An older server, which knows no `_yi/settle`.
    pub older: bool,
    /// One side is gone or no text, so nothing is settled by line.
    pub whole: Option<Whole>,
    /// What its language server finds, by the operation that asks for it; one with nothing here
    /// is left waiting. The server says so itself with `state` in place of `items`.
    pub finds: BTreeMap<&'static str, Value>,
    /// Every question about code, as [`code_ask`] writes it, oldest first.
    pub code_asks: Vec<String>,
    /// The questions about code it has not answered.
    waiting: Vec<(Value, Value)>,
}

impl Host {
    pub fn on(id: &DraftId, path: &str, disk: &str) -> Host {
        let disk = disk.to_owned();
        Host {
            path: path.to_owned(),
            thread: id.thread.as_str().to_owned(),
            text: disk.clone(),
            was: disk.clone(),
            base: disk.clone(),
            disk,
            read_only: None,
            pieces: None,
            over: String::new(),
            yours: String::new(),
            older: false,
            whole: None,
            finds: BTreeMap::new(),
            code_asks: Vec::new(),
            waiting: Vec::new(),
        }
    }

    fn drop_draft(&mut self) {
        self.pieces = None;
        self.text.clone_from(&self.disk);
        self.was.clone_from(&self.disk);
        self.base.clone_from(&self.disk);
    }

    /// Its language server answers `does` with these items, written as JSON.
    pub fn find(&mut self, does: &'static str, items: &str) {
        let items = serde_json::from_str(items).unwrap_or_default();
        self.finds.insert(does, items);
    }

    /// The answer of its language server, when there is one.
    fn helps(&mut self, ask: &Value) -> Option<Value> {
        let does = ask["operation"].as_str().unwrap_or_default();
        self.code_asks.push(named(ask));
        let mut said = json!({"operation": does, "state": "ready", "server": "rust-analyzer",
            "hash": ask["over"], "trust": "restricted"});
        match self.finds.get(does)? {
            Value::Array(items) => said["items"] = json!(items),
            Value::Object(whole) => said.as_object_mut()?.extend(whole.clone()),
            _ => return None,
        }
        Some(said)
    }

    /// Answers the last question a person waits for, about the text it was asked on.
    pub fn late(&mut self, model: &mut Model, items: &str) {
        let items: Value = serde_json::from_str(items).unwrap_or_default();
        let person = |(_, ask): &(Value, Value)| {
            let does = ask["operation"].as_str();
            !matches!(does, Some("diagnostics" | "hints" | "servers"))
        };
        let Some(at) = self.waiting.iter().rposition(person) else {
            return;
        };
        let (id, ask) = self.waiting.remove(at);
        let said = json!({"operation": ask["operation"], "state": "ready", "hash": ask["over"],
            "server": "rust-analyzer", "items": items});
        let line = json!({"jsonrpc": "2.0", "id": id, "result": said});
        let effects = step(model, Msg::Wire(WireEvent::Line(line.to_string())));
        self.answer(model, effects);
    }

    /// The answer to a change over several files, when there is one, noted by the edits it keeps.
    fn edits(&mut self, ask: &Value) -> Option<Value> {
        let kept = ask["keep"].as_array().into_iter().flatten();
        let kept: Vec<&str> = kept.filter_map(Value::as_str).collect();
        self.code_asks.push(format!("edits {}", kept.join(" ")));
        self.finds.get("edits").cloned()
    }

    fn standing(&self, whole: bool) -> Value {
        let dirty = self.text != self.base;
        let mut said = json!({"path": self.path, "hash": hash(self.text.as_bytes()),
            "base": hash(self.base.as_bytes()), "disk": hash(self.disk.as_bytes()),
            "dirty": dirty});
        if let Some(why) = &self.read_only {
            said["readOnly"] = json!(why);
        }
        if whole {
            said["text"] = json!(self.text);
        }
        if whole && dirty {
            said["was"] = json!(self.was);
        }
        if self.base != self.disk && dirty {
            said["theirs"] = json!(self.disk);
        }
        said
    }

    fn carry(&mut self, ask: &Value) -> Value {
        let number = |field: &str| ask[field].as_u64().and_then(|n| usize::try_from(n).ok());
        match ask["do"].as_str() {
            Some("edit") => {
                let (at, cut) = (number("at").unwrap_or(0), number("cut").unwrap_or(0));
                let (head, tail) = (self.text.get(..at), self.text.get(at.saturating_add(cut)..));
                let put = ask["put"].as_str().unwrap_or_default();
                let text = format!("{}{put}{}", head.unwrap_or(""), tail.unwrap_or(""));
                self.types(&text);
                self.standing(false)
            }
            Some("save") if self.base == self.disk => {
                self.disk.clone_from(&self.text);
                self.drop_draft();
                self.standing(false)
            }
            Some("keep") => {
                self.base.clone_from(&self.disk);
                self.was.clone_from(&self.disk);
                self.standing(true)
            }
            Some("drop") => {
                self.drop_draft();
                self.standing(true)
            }
            _ => {
                if self.text == self.was {
                    self.drop_draft();
                }
                self.standing(true)
            }
        }
    }

    /// The draft becomes `text`, typed here or in another app.
    pub fn types(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        if let Some(pieces) = &mut self.pieces {
            typed(pieces, &self.text);
        }
        self.stand();
    }

    /// The draft stands on the file it was merged with once no clash is open, and not before.
    fn stand(&mut self) {
        if self
            .pieces
            .as_deref()
            .is_some_and(|pieces| left(pieces) == 0)
        {
            self.base.clone_from(&self.over);
        }
    }

    /// `_yi/settle`, over lines compared one with one.
    fn settle(&mut self, ask: SettleAsk, now: u64) -> SettleResult {
        let mut stale = false;
        match ask {
            SettleAsk::Start { again } => {
                if self.pieces.is_none() {
                    self.yours.clone_from(&self.text);
                }
                if again || self.pieces.is_none() || self.over != self.disk {
                    let (yours, theirs) =
                        (hunks(&self.was, &self.yours), hunks(&self.was, &self.disk));
                    let sides = ((&*self.yours, &*yours), (&*self.disk, &*theirs));
                    self.pieces = Some(merged(&self.was, sides.0, sides.1));
                    self.over.clone_from(&self.disk);
                }
            }
            SettleAsk::Pick {
                id,
                side,
                text,
                saw,
            } => {
                let pieces = self.pieces.get_or_insert_default();
                stale = !pick(pieces, &id, side, text, saw.as_deref());
            }
        }
        let pieces = self.pieces.clone().unwrap_or_default();
        self.text = text_of(&pieces);
        self.stand();
        let pieces = if self.whole.is_none() {
            pieces
        } else {
            Vec::new()
        };
        SettleResult {
            path: self.path.clone(),
            hash: hash(self.text.as_bytes()),
            pieces,
            whole: self.whole.clone(),
            stale,
            yours_at: Some(now.saturating_sub(120_000)),
            theirs_at: Some(now.saturating_sub(60_000)),
            ..SettleResult::default()
        }
    }

    /// Answers every draft and language ask among `effects`, and what those answers ask for.
    pub fn answer(&mut self, model: &mut Model, mut effects: Vec<Effect>) {
        while !effects.is_empty() {
            let mut next = Vec::new();
            for effect in effects {
                let Effect::Wire(request) = effect else {
                    continue;
                };
                let Ok(asked) = serde_json::from_str::<Value>(&request.line) else {
                    continue;
                };
                let settles = asked["method"] == SETTLE_METHOD;
                let result = match asked["method"].as_str() {
                    Some("_yi/draft") => Some(self.carry(&asked["params"])),
                    Some("_yi/lsp") => self.helps(&asked["params"]),
                    Some("_yi/edits") => self.edits(&asked["params"]),
                    Some(SETTLE_METHOD) if self.older => Some(Value::Null),
                    Some(SETTLE_METHOD) => {
                        let params =
                            serde_json::from_value::<SettleParams>(asked["params"].clone());
                        params
                            .ok()
                            .map(|params| json!(self.settle(params.ask, model.now.0)))
                    }
                    _ => None,
                };
                let Some(result) = result else {
                    if asked["method"] == "_yi/lsp" {
                        self.waiting
                            .push((asked["id"].clone(), asked["params"].clone()));
                    }
                    continue;
                };
                let line = match settles && self.older {
                    true => json!({"jsonrpc": "2.0", "id": asked["id"],
                        "error": {"code": -32601, "message": "unknown method"}}),
                    false => json!({"jsonrpc": "2.0", "id": asked["id"], "result": result}),
                };
                let line = Msg::Wire(WireEvent::Line(line.to_string()));
                next.extend(step(model, line));
            }
            effects = next;
        }
    }

    /// The agent writes `text` to the file, and the server says that it moved.
    pub fn yi_writes(&mut self, model: &mut Model, text: &str) {
        self.disk = text.to_owned();
        let file = &self.path;
        let patch = format!("--- a/{file}\n+++ b/{file}\n");
        let ended = json!({"type": "tool_execution_end", "toolCallId": "t1", "toolName": "edit",
            "isError": false, "result": {"content": [], "details": {"patch": patch}}});
        let moved = json!({"sessionUpdate": "_yi/draft_changed", "path": self.path, "dirty": true,
            "disk": hash(text.as_bytes()), "hash": hash(self.text.as_bytes())});
        let told = json!({"sessionUpdate": "_yi/event", "seq": 1, "event": ended});
        for update in [told, moved] {
            let line = json!({"jsonrpc": "2.0", "method": "session/update",
                "params": {"sessionId": self.thread, "update": update}});
            let line = Msg::Wire(WireEvent::Line(line.to_string()));
            let effects = step(model, line);
            self.answer(model, effects);
        }
    }
}

/// Where `new` differs from `old`: the lines of the longest common run of lines stay.
fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let mut kept: Vec<Vec<usize>> =
        vec![vec![0; new.len().saturating_add(1)]; old.len().saturating_add(1)];
    let at = |kept: &[Vec<usize>], a: usize, b: usize| {
        kept.get(a).and_then(|row| row.get(b)).copied().unwrap_or(0)
    };
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            let longest = match old.get(a) == new.get(b) {
                true => at(&kept, a.saturating_add(1), b.saturating_add(1)).saturating_add(1),
                false => at(&kept, a.saturating_add(1), b).max(at(&kept, a, b.saturating_add(1))),
            };
            if let Some(cell) = kept.get_mut(a).and_then(|row| row.get_mut(b)) {
                *cell = longest;
            }
        }
    }
    let (mut a, mut b, mut hunks) = (0, 0, Vec::<Hunk>::new());
    while a < old.len() || b < new.len() {
        if a < old.len() && old.get(a) == new.get(b) {
            (a, b) = (a.saturating_add(1), b.saturating_add(1));
            continue;
        }
        let gone = b >= new.len()
            || a < old.len()
                && at(&kept, a.saturating_add(1), b) >= at(&kept, a, b.saturating_add(1));
        let (from, to) = (a, b);
        match gone {
            true => a = a.saturating_add(1),
            false => b = b.saturating_add(1),
        }
        match hunks.last_mut() {
            Some(last) if last.old.end == from && last.new.end == to => {
                (last.old.end, last.new.end) = (a, b);
            }
            _ => hunks.push(Hunk {
                old: from..a,
                new: to..b,
            }),
        }
    }
    hunks
}
