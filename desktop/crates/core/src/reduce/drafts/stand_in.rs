//! A server's side of one draft, with no server: a scene and a test answer the app's real asks
//! with it, so what they show is the reducer's own state.

use serde_json::{Value, json};
use yi_types::draft::hash;

use super::DraftId;
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::wire::event::WireEvent;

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
        }
    }

    fn drop_draft(&mut self) {
        self.text.clone_from(&self.disk);
        self.was.clone_from(&self.disk);
        self.base.clone_from(&self.disk);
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
                self.text = format!("{}{put}{}", head.unwrap_or(""), tail.unwrap_or(""));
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

    /// Answers every draft ask among `effects`, and what those answers ask for.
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
                if asked["method"] != "_yi/draft" {
                    continue;
                }
                let result = self.carry(&asked["params"]);
                let line = json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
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
