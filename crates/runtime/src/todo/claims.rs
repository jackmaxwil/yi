use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Attribution, Content, UserContent};
use yi_types::plan::doc::TodoState;
use yi_types::todo::{Claim, TodoList};

use crate::AgentSession;

enum CaptureCall {
    Bash(Vec<PathBuf>),
    Read(PathBuf),
}

fn capture_paths(command: &str) -> Vec<PathBuf> {
    let mut paths = yi_permission::redirect_paths(command);
    for words in yi_permission::command_segments(command) {
        if words.first().and_then(|word| word.rsplit('/').next()) != Some("cp")
            || words
                .iter()
                .any(|word| word.starts_with("-t") || word.starts_with("--target-directory"))
        {
            continue;
        }
        let mut operands = words
            .iter()
            .skip(1)
            .filter(|word| !word.starts_with('-') && !word.contains(['<', '>']))
            .rev();
        if let (Some(target), Some(_)) = (operands.next(), operands.next()) {
            paths.push(target.clone());
        }
    }
    paths
        .iter()
        .map(|path| yi_permission::lexical_normalize(path.as_ref()))
        .collect()
}

/// The digit runs [`super::coupling::numbers_of`] can ask about: three digits or more.
fn digit_runs(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|run| run.len() >= 3)
        .map(str::to_owned)
}

#[derive(Default)]
pub struct History {
    scanned_seq: u64,
    seen: String,
    figures: HashSet<String>,
    asked: String,
    written: Vec<(String, String)>,
    touched: Option<u64>,
    claims: Vec<Claim>,
    pictured: bool,
    ran: String,
    pending: HashMap<String, CaptureCall>,
    captures: HashSet<PathBuf>,
}

impl History {
    fn observe_records(
        &mut self,
        store: &yi_session::SharedSession,
    ) -> (usize, Vec<(String, String)>) {
        let mut after = self.scanned_seq;
        let mut entries = Vec::new();
        yi_session::lock_session(store).find_on_branch("main", |entry| {
            if entry.seq() < after {
                *self = Self::default();
                after = 0;
            }
            if entry.seq() <= after {
                return Some(());
            }
            entries.push(entry.clone());
            None
        });
        let count = entries.len();
        entries.reverse();
        let mut records = Vec::new();
        for entry in entries {
            self.scanned_seq = self.scanned_seq.max(entry.seq());
            let Entry::Message { message, .. } = entry else {
                continue;
            };
            records.extend(
                records_of(&message)
                    .into_iter()
                    .map(|(id, text)| (id.to_owned(), text.to_owned())),
            );
            for (id, command) in super::coupling::commands_of(&message) {
                let paths = capture_paths(&command);
                self.pending.insert(id, CaptureCall::Bash(paths));
            }
            match message {
                AgentMessage::User {
                    content: UserContent::Text(text),
                    attribution,
                    ..
                } => {
                    if attribution == Attribution::User {
                        self.figures.extend(digit_runs(&self.seen));
                        self.seen.clear();
                        self.written.clear();
                        self.pictured = false;
                        self.ran.clear();
                        self.pending.clear();
                        self.captures.clear();
                    }
                    self.seen.push_str(&text);
                    self.seen.push('\n');
                    self.asked.push_str(&text);
                    self.asked.push('\n');
                }
                AgentMessage::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    is_error,
                    details,
                    ..
                } => {
                    let captured = match self.pending.remove(&tool_call_id) {
                        Some(CaptureCall::Bash(paths))
                            if tool_name == "bash"
                                && !is_error
                                && details.as_ref().is_none_or(|d| {
                                    d.get("exitCode").and_then(serde_json::Value::as_i64) == Some(0)
                                }) =>
                        {
                            self.captures.extend(paths);
                            false
                        }
                        Some(CaptureCall::Read(path)) if tool_name == "read" && !is_error => {
                            self.captures.contains(&path)
                        }
                        _ => false,
                    };
                    for block in content {
                        match block {
                            Content::Text { text, .. } => {
                                self.seen.push_str(&text);
                                self.seen.push('\n');
                                if matches!(tool_name.as_str(), "bash" | "ipython") {
                                    self.ran.push_str(&text);
                                    self.ran.push('\n');
                                }
                            }
                            Content::Image { .. }
                                if !is_error && (tool_name == "bash" || captured) =>
                            {
                                self.pictured = true;
                            }
                            _ => {}
                        }
                    }
                }
                AgentMessage::Assistant { content, .. } => {
                    for block in content {
                        let Content::ToolCall {
                            id,
                            name,
                            arguments,
                            ..
                        } = block
                        else {
                            continue;
                        };
                        if name == "read"
                            && let Some(path) =
                                arguments.get("path").and_then(serde_json::Value::as_str)
                        {
                            let path = yi_permission::lexical_normalize(path.as_ref());
                            self.pending.insert(id, CaptureCall::Read(path));
                        }
                        if name != "write" {
                            continue;
                        }
                        let path = arguments.get("path").and_then(serde_json::Value::as_str);
                        let body = arguments.get("content").and_then(serde_json::Value::as_str);
                        if let (Some(path), Some(body)) = (path, body)
                            && super::coupling::data_path(path)
                        {
                            self.written.push((path.to_owned(), body.to_owned()));
                        }
                    }
                }
                _ => {}
            }
        }
        (count, records)
    }

    pub fn claims_cached(
        &mut self,
        list: &TodoList,
        store: &yi_session::SharedSession,
        touched: u64,
    ) -> Vec<Claim> {
        if self.touched != Some(touched) {
            self.scanned_seq = 0;
            self.seen.clear();
            self.figures.clear();
            self.written.clear();
            self.asked.clear();
            self.claims.clear();
            self.pictured = false;
            self.ran.clear();
            self.pending.clear();
            self.captures.clear();
        }
        let previous = std::mem::take(&mut self.claims);
        let (_, records) = self.observe_records(store);
        if self.touched == Some(touched) && records.is_empty() {
            self.claims = previous;
            return self.claims.clone();
        }
        self.claims = claims_from_records(list, &records)
            .into_iter()
            .map(|mut claim| {
                if claim.observed.is_none() {
                    claim.observed = previous
                        .iter()
                        .find(|old| old.label == claim.label)
                        .and_then(|old| old.observed.clone());
                }
                claim
            })
            .collect();
        self.touched = Some(touched);
        self.claims.clone()
    }

    pub(crate) fn start_prompt(&mut self) {
        self.written.clear();
        self.asked.clear();
    }

    pub(crate) fn seen(&self) -> &str {
        &self.seen
    }

    /// An earlier prompt of this session, or a tool run for it, showed this number.
    pub(crate) fn showed(&self, number: &str) -> bool {
        self.figures.contains(number)
    }

    /// A tool printed `span` since the typed prompt, and the prompt's own words did not.
    pub(crate) fn printed(&self, span: &str) -> bool {
        self.ran.contains(span) && !self.asked.contains(span)
    }

    pub(crate) fn pictured(&self) -> bool {
        self.pictured
    }

    pub(crate) fn written(&self) -> &[(String, String)] {
        &self.written
    }

    /// The prompt named this path or a path with the same whole file name.
    pub(crate) fn names(&self, path: &str) -> bool {
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path);
        let name_char =
            |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@' | '~' | '%');
        [path, name].into_iter().any(|needle| {
            self.asked.match_indices(needle).any(|(at, _)| {
                let before = self
                    .asked
                    .get(..at)
                    .and_then(|head| head.chars().next_back());
                let tail = self
                    .asked
                    .get(at.saturating_add(needle.len())..)
                    .unwrap_or("");
                let after = tail.trim_start_matches('.').chars().next();
                let separated = tail.chars().next().is_some_and(|c| matches!(c, '/' | '\\'));
                !before.is_some_and(name_char) && !after.is_some_and(name_char) && !separated
            })
        })
    }
}

pub fn claims(list: &TodoList, entries: &[Entry]) -> Vec<Claim> {
    let records: Vec<(String, String)> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Message { message, .. } => Some(message),
            _ => None,
        })
        .flat_map(records_of)
        .map(|(id, text)| (id.to_owned(), text.to_owned()))
        .collect();
    claims_from_records(list, &records)
}

fn claims_from_records(list: &TodoList, records: &[(String, String)]) -> Vec<Claim> {
    list.items()
        .filter(|item| matches!(item.state, TodoState::Done { .. }))
        .map(|item| {
            let spans = quoted(item.evidence.as_deref().unwrap_or(""));
            let observed = records
                .iter()
                .find(|(_, text)| spans.iter().any(|span| text.contains(span)))
                .map(|(id, _)| id.clone());
            Claim {
                label: item.label.as_str().to_owned(),
                observed,
            }
        })
        .collect()
}

pub fn session_claims(session: &AgentSession) -> Vec<Claim> {
    let (Some(todos), Some(store)) = (session.todos(), session.store()) else {
        return Vec::new();
    };
    let Ok(mut history) = todos.history.lock() else {
        return Vec::new();
    };
    history.claims_cached(&todos.list(), &store, todos.touched())
}
pub(crate) fn quoted(evidence: &str) -> Vec<&str> {
    evidence
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::trim)
        .filter(|span| span.chars().count() >= 4)
        .collect()
}

/// Invariant: the list's own calls carry the evidence under test, so they can never observe it.
fn records_of(message: &AgentMessage) -> Vec<(&str, &str)> {
    let own = |name: &str| name == crate::todo::tool::NAME || name == "plan";
    match message {
        AgentMessage::Assistant { content, .. } => content
            .iter()
            .flat_map(|block| match block {
                Content::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } if !own(name) => arguments
                    .values()
                    .filter_map(|value| value.as_str().map(|text| (id.as_str(), text)))
                    .collect(),
                _ => Vec::new(),
            })
            .collect(),
        AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            content,
            ..
        } if !own(tool_name) => content
            .iter()
            .filter_map(|block| match block {
                Content::Text { text, .. } => Some((tool_call_id.as_str(), text.as_str())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_text_covers_only_the_current_typed_prompt() -> Result<(), Box<dyn std::error::Error>> {
        let store = std::sync::Arc::new(std::sync::Mutex::new(
            yi_session::SessionStore::in_memory(yi_session::SessionMetadata {
                id: "bounded-claims".to_owned(),
                created_at: 0,
                parent_session_id: None,
                name: None,
            }),
        ));
        for (seq, text) in [(1, "old prompt"), (2, "current prompt")] {
            let entry = Entry::Message {
                id: format!("e{seq}"),
                message: serde_json::from_value(serde_json::json!({
                    "role": "user", "content": text, "attribution": "user", "timestamp": seq
                }))?,
                terminate: None,
                parent_id: None,
                seq,
                timestamp: seq,
            };
            yi_session::lock_session(&store).append_entry(entry, "main")?;
        }
        let mut history = History::default();
        assert_eq!(history.observe_records(&store).0, 2);
        assert_eq!(history.seen(), "current prompt\n");
        let entry = Entry::Message {
            id: "e3".to_owned(),
            message: serde_json::from_value(serde_json::json!({
                "role": "user", "content": "next prompt", "attribution": "user", "timestamp": 3
            }))?,
            terminate: None,
            parent_id: None,
            seq: 3,
            timestamp: 3,
        };
        yi_session::lock_session(&store).append_entry(entry, "main")?;
        assert_eq!(
            history.observe_records(&store).0,
            1,
            "only the appended entry is read"
        );
        assert_eq!(history.seen(), "next prompt\n");
        Ok(())
    }
}
