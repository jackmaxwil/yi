//! `_yi/shutdown` and `_yi/ps`: stopping the daemon, and what it serves.

use serde_json::{Value, json};

use super::{ClientId, Input, Supervisor, result_frame, stopped_marker};

/// What a close or a delete ends once the worker answers it.
pub(super) enum Ends {
    Loaded(String),
    Session(String),
}

pub(super) fn ends_of(frame: &Value) -> Option<Ends> {
    let id = frame.pointer("/params/sessionId")?.as_str()?.to_owned();
    match frame["method"].as_str()? {
        "session/close" => Some(Ends::Loaded(id)),
        "session/delete" => Some(Ends::Session(id)),
        _ => None,
    }
}

/// How long the daemon lets its workers settle before killing them: none after a handover or a forced stop.
pub(super) fn settle(handed_over: bool, drop_workers: bool) -> std::time::Duration {
    if handed_over || drop_workers {
        std::time::Duration::ZERO
    } else {
        yi_runtime::stop::SETTLE
    }
}

fn busy(state: Option<&str>) -> bool {
    matches!(state, Some("running" | "requires_action"))
}

impl Supervisor {
    pub(super) fn ends(&mut self, ends: Option<Ends>, answered: bool) {
        let session_id = match ends.filter(|_| answered) {
            Some(Ends::Loaded(id)) => id,
            Some(Ends::Session(id)) => {
                self.sessions.remove(&id);
                self.cwd_from_disk.remove(&id);
                self.pty_sweep();
                return self.persist();
            }
            None => return,
        };
        let Some(entry) = self.sessions.get_mut(&session_id) else {
            return;
        };
        entry.attached.clear();
        entry.turns.clear();
        entry.schemas.clear();
        entry.loaded = false;
        entry.last_state = Some("idle".to_owned());
    }

    pub(super) fn control(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        if frame["method"] == "_yi/ps" {
            self.ps(client, id);
            return;
        }
        if let Some(id) = id {
            self.send_client(client, result_frame(id, crate::method::empty()));
        }
        let _ = std::fs::write(stopped_marker(&self.options.socket), b"");
        let force = frame.pointer("/params/force").and_then(Value::as_bool) == Some(true);
        let _ = self.input.send(if force {
            Input::ShutdownNow
        } else {
            Input::Shutdown
        });
    }

    fn ps(&self, client: ClientId, id: Option<Value>) {
        let Some(id) = id else { return };
        let mut sessions: Vec<Value> = self
            .sessions
            .iter()
            .filter(|(_, entry)| !entry.provisional)
            .filter(|(_, entry)| {
                entry.loaded || !entry.attached.is_empty() || busy(entry.last_state.as_deref())
            })
            .map(|(session_id, entry)| {
                json!({
                    "sessionId": session_id,
                    "cwd": entry.root,
                    "name": entry.name,
                    "loaded": entry.loaded,
                    "attached": !entry.attached.is_empty(),
                    "running": busy(entry.last_state.as_deref()),
                    "lastEventMs": entry.last_event_ms,
                })
            })
            .collect();
        sessions.sort_by_key(|row| {
            std::cmp::Reverse(row.get("lastEventMs").and_then(Value::as_u64).unwrap_or(0))
        });
        let mut workers: Vec<Value> = self
            .workers
            .iter()
            .map(|(root, worker)| {
                json!({
                    "root": root,
                    "pid": worker.child.id(),
                    "generation": worker.generation,
                })
            })
            .collect();
        workers.sort_by(|left, right| {
            let root = |row: &Value| {
                row.get("root")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            root(left).cmp(&root(right))
        });
        let answer = json!({
            "pid": std::process::id(),
            "version": self.options.agent_version,
            "socket": self.options.socket.display().to_string(),
            "sessions": sessions,
            "workers": workers,
            "keeps": self.keeps(client),
            "stays": self.stays(),
        });
        self.send_client(client, result_frame(id, answer));
    }
}
