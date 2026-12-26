use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};

use crate::history::{self, Corpus};

const SEARCH_LIMIT_DEFAULT: usize = 8;
const SEARCH_LIMIT_MAX: usize = 20;

fn text(input: &Map<String, Value>, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn limit(input: &Map<String, Value>) -> usize {
    input
        .get("limit")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(SEARCH_LIMIT_DEFAULT)
        .clamp(1, SEARCH_LIMIT_MAX)
}

fn session_row(
    id: String,
    title: Option<String>,
    cwd: Option<PathBuf>,
    snippet: Option<String>,
    prompt: Option<String>,
) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), Value::String(id));
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        row.insert("title".to_owned(), Value::String(title));
    }
    if let Some(cwd) = cwd {
        row.insert("cwd".to_owned(), Value::String(cwd.display().to_string()));
    }
    if let Some(snippet) = snippet {
        row.insert("snippet".to_owned(), Value::String(snippet));
    }
    if let Some(prompt) = prompt {
        row.insert("prompt".to_owned(), Value::String(prompt));
    }
    Value::Object(row)
}

fn title_map(sessions_dir: &Path) -> std::collections::HashMap<String, String> {
    let mut titles = std::collections::HashMap::new();
    for dir in history::session_dirs(sessions_dir) {
        for metadata in yi_session::list_dir(&dir).unwrap_or_default() {
            if let Some(name) = metadata.name {
                titles.insert(metadata.id.clone(), name);
            }
        }
    }
    titles
}

pub fn search_tool(sessions_dir: PathBuf, cwd: PathBuf, current: String) -> Arc<dyn Tool> {
    Arc::new(SearchSessions {
        sessions_dir,
        cwd,
        current,
    })
}

struct SearchSessions {
    sessions_dir: PathBuf,
    cwd: PathBuf,
    current: String,
}

impl SearchSessions {
    fn rows(&self, input: &Map<String, Value>) -> Result<Vec<Value>, String> {
        let query = text(input, "query").unwrap_or_default();
        let limit = limit(input);
        let all = input.get("all").and_then(Value::as_bool).unwrap_or(false);
        let files = if all {
            let mut files = history::all_sessions(&self.sessions_dir).files;
            files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
            files
        } else {
            history::repo_sessions(&self.sessions_dir, &self.cwd).files
        };
        let files: Vec<PathBuf> = files
            .into_iter()
            .filter(|file| {
                file.file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".jsonl"))
                    .and_then(|stem| stem.split_once('_'))
                    .is_none_or(|(_, id)| id != self.current)
            })
            .collect();
        let titles = title_map(&self.sessions_dir);
        if query.is_empty() {
            let mut sessions = Vec::new();
            for file in files.iter().rev() {
                let Some(id) = file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".jsonl"))
                    .and_then(|stem| stem.split_once('_'))
                    .map(|(_, id)| id.to_owned())
                else {
                    continue;
                };
                let cwd = history::session_cwd(&self.sessions_dir, &id);
                sessions.push(session_row(
                    id.clone(),
                    titles.get(&id).cloned(),
                    cwd,
                    None,
                    None,
                ));
                if sessions.len() >= limit {
                    break;
                }
            }
            return Ok(sessions);
        }
        let index = Corpus::default().index(&files);
        let found = history::search_reply(&index, &query, 0, limit, 0);
        let empty = Vec::new();
        let hits = found
            .get("hits")
            .and_then(Value::as_array)
            .unwrap_or(&empty);
        let mut seen = BTreeSet::new();
        let mut sessions = Vec::new();
        for hit in hits {
            let Some(id) = hit.get("session").and_then(Value::as_str) else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            sessions.push(session_row(
                id.to_owned(),
                titles.get(id).cloned(),
                history::session_cwd(&self.sessions_dir, id),
                hit.get("snippet")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                None,
            ));
        }
        Ok(sessions)
    }
}

pub(crate) const SESSION_SEARCH_GUIDE: &str = "Find another full Yi session by text and open it: results are sessions, not subagents and not this session's own transcript. `query` matches session text and an empty query lists the most recent; `limit` caps how many come back and `all` widens the search past this project's sessions. Each result names a session the `read` tool can open.";

pub(crate) fn search_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "Text to find; empty lists recent."},
            "limit": {"type": "integer", "minimum": 1, "maximum": SEARCH_LIMIT_MAX, "description": "Max sessions."},
            "all": {"type": "boolean", "description": "Every session directory."}
        },
        "required": ["query"]
    })
}

impl Tool for SearchSessions {
    fn name(&self) -> &str {
        "session_search"
    }

    fn description(&self) -> &str {
        "Find other full Yi sessions by text; each result opens. Guide: read(\"yi://tools/session_search\")."
    }

    fn schema(&self) -> Value {
        search_schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn execute(&self, input: Map<String, Value>, _context: &ToolContext) -> ToolOutput {
        let sessions = match self.rows(&input) {
            Ok(sessions) => sessions,
            Err(error) => return error_output(error),
        };
        let mut out = if sessions.is_empty() {
            "No matching sessions.".to_owned()
        } else {
            format!("{} session(s):\n", sessions.len())
        };
        for row in &sessions {
            let id = row.get("id").and_then(Value::as_str).unwrap_or("");
            let title = row
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("untitled");
            out.push_str(&format!("- {title} ({id})"));
            if let Some(snippet) = row.get("snippet").and_then(Value::as_str) {
                out.push_str(&format!(": {snippet}"));
            }
            out.push('\n');
        }
        let mut output = text_output(out);
        output.result.details = json!({ "sessions": sessions });
        output
    }
}

pub fn new_tool(sessions_dir: PathBuf, cwd: PathBuf) -> Arc<dyn Tool> {
    Arc::new(NewSession { sessions_dir, cwd })
}

struct NewSession {
    sessions_dir: PathBuf,
    cwd: PathBuf,
}

pub(crate) const SESSION_NEW_GUIDE: &str = "Start a new full parent session rather than a subagent: its card opens and submits `prompt` as the first message. Reach for it when the work is the user's to run in parallel, not a step of this turn. `title` labels the card.";

pub(crate) fn new_session_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "prompt": {"type": "string", "description": "Task to start."},
            "title": {"type": "string", "description": "Short title."}
        },
        "required": ["prompt"]
    })
}

impl Tool for NewSession {
    fn name(&self) -> &str {
        "session_new"
    }

    fn description(&self) -> &str {
        "Create a full Yi session, not a subagent; its card opens and submits the prompt. Guide: read(\"yi://tools/session_new\")."
    }

    fn schema(&self) -> Value {
        new_session_schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Write
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        if text(input, "prompt").is_none() {
            return Err("`prompt` is the task for the new session.".to_owned());
        }
        Ok(())
    }

    fn execute(&self, input: Map<String, Value>, _context: &ToolContext) -> ToolOutput {
        let Some(prompt) = text(&input, "prompt") else {
            return error_output("`prompt` is the task for the new session.");
        };
        let title = text(&input, "title").unwrap_or_else(|| {
            let first = prompt.lines().next().unwrap_or("New session");
            let mut title: String = first.chars().take(60).collect();
            if title.chars().count() < first.chars().count() {
                title.push('…');
            }
            title
        });
        let mut repo = JsonlRepo::new(self.sessions_dir.clone(), self.cwd.display().to_string());
        let store = match repo.create(CreateOptions::default()) {
            Ok(store) => store,
            Err(error) => return error_output(format!("could not create session: {error}")),
        };
        if let Err(error) = lock_session(&store).set_name(Some(title.clone())) {
            return error_output(format!("could not name session: {error}"));
        }
        let id = lock_session(&store).metadata().id.clone();
        let mut output = text_output(format!(
            "Started full session {title} ({id}). Use the Open session button on this card to jump in."
        ));
        output.result.details = json!({
            "sessions": [{
                "id": id,
                "title": title,
                "cwd": self.cwd.display().to_string(),
                "prompt": prompt,
            }]
        });
        output
    }
}

pub(crate) fn wire_tools(
    tools: &mut Vec<Arc<dyn Tool>>,
    wiring: &crate::wiring::RuntimeWiring,
    current: Option<String>,
) {
    let Some(sessions_dir) = &wiring.sessions_dir else {
        return;
    };
    tools.push(search_tool(
        sessions_dir.clone(),
        wiring.cwd.clone(),
        current.unwrap_or_default(),
    ));
    if wiring.depth == 0 {
        tools.push(new_tool(sessions_dir.clone(), wiring.cwd.clone()));
        tools.push(offer_tool());
    }
}

pub fn offer_tool() -> Arc<dyn Tool> {
    Arc::new(Offer)
}

struct Offer;

const OFFER_LIMIT: usize = 3;

fn offered_tasks(input: &Map<String, Value>) -> Result<Vec<Value>, String> {
    let Some(tasks) = input.get("tasks").and_then(Value::as_array) else {
        return Err("offer needs a `tasks` array".to_owned());
    };
    if tasks.is_empty() || tasks.len() > OFFER_LIMIT {
        return Err(format!("offer takes one to {OFFER_LIMIT} tasks"));
    }
    tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let title = task
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("task {} needs a title", index.saturating_add(1)))?;
            let prompt = task
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("task {} needs a prompt", index.saturating_add(1)))?;
            let why = task
                .get("why")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty());
            Ok(json!({"title": title, "prompt": prompt, "why": why}))
        })
        .collect()
}

pub(crate) const OFFER_GUIDE: &str = "Offer one to three tasks to the user and end the turn: each row carries a Do here and a Start in a new parent row. `tasks` is the list, best first, each with `title`, the self-contained `prompt` a new parent would start from, and a one-line `why`. Use it when the next work is the user's choice.";

pub(crate) fn offer_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tasks": {
                "type": "array",
                "minItems": 1,
                "maxItems": OFFER_LIMIT,
                "description": "One to three tasks, best first",
                "items": {
                    "type": "object",
                    "properties": {
                        "title": {"type": "string", "description": "Short task title"},
                        "prompt": {"type": "string", "description": "The self-contained task"},
                        "why": {"type": "string", "description": "One line: why this task"}
                    },
                    "required": ["title", "prompt"]
                }
            }
        },
        "required": ["tasks"]
    })
}

impl Tool for Offer {
    fn name(&self) -> &str {
        "offer"
    }

    fn description(&self) -> &str {
        "Offer one to three tasks to the user; each row chooses do here or start a new parent session. Guide: read(\"yi://tools/offer\")."
    }

    fn schema(&self) -> Value {
        offer_schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn rests_on_earlier(&self) -> bool {
        true
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        offered_tasks(input).map(|_| ())
    }

    fn execute(&self, input: Map<String, Value>, _context: &ToolContext) -> ToolOutput {
        let tasks = match offered_tasks(&input) {
            Ok(tasks) => tasks,
            Err(error) => return error_output(error),
        };
        let mut out = format!(
            "Offered {} task(s). The card carries a Do here and a Start in a new parent row for each.\n",
            tasks.len()
        );
        for task in &tasks {
            let title = task.get("title").and_then(Value::as_str).unwrap_or("task");
            out.push_str(&format!("- {title}\n"));
            if let Some(why) = task.get("why").and_then(Value::as_str) {
                out.push_str(&format!("  {why}\n"));
            }
        }
        out.push_str(
            "The user's click is the next message: do the task here, or call session_new for a new parent.",
        );
        let mut output = text_output(out);
        output.result.details = json!({"offers": tasks});
        output.result.terminate = Some(true);
        output
    }
}
