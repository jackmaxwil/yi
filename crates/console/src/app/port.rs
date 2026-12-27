//! The remote port: the chat's session touches become daemon requests, and the `_yi/*`
//! updates the daemon streams decode into the chat's own events.

use agent_client_protocol_schema::v2 as acp;
use serde_json::Value;
use yi_tui::hud::GoalView;
use yi_tui::{Answer, AskChoice, Reply, SessionPort};
use yi_types::entry::Entry;
use yi_types::event::AgentEvent;
use yi_types::model::{Effort, Model};
use yi_types::subagent::ChildUpdate;
use yi_types::todo::TodoList;

#[derive(Debug, Clone, PartialEq)]
pub enum PortRequest {
    RewindFiles(String),
    Rewind(String),
    New,
    Undo,
    Slash(String),
    Select(Box<Model>, Effort),
    Plan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSeq(pub u64);

impl EventSeq {
    pub fn follows(self, previous: Option<Self>) -> bool {
        previous.is_none_or(|previous| previous.0.checked_add(1) == Some(self.0))
    }
}

#[derive(Default)]
pub struct RemotePort {
    pub queue: Vec<PortRequest>,
    /// Invariant: whole on purpose, images included: `/tree` and the cell-to-entry match in
    /// [`RemotePort::drawn`] read every entry.
    entries: Vec<Entry>,
    leaf: Option<String>,
    /// Entries from the active branch committed since the last replay, in ancestry order.
    committed: Vec<Entry>,
    /// The goal as the daemon sent it, whole: the status row and the findings read different fields.
    goal: Option<Value>,
    todos: Option<TodoList>,
    claims: Vec<yi_types::todo::Claim>,
    plan: Option<yi_tui::hud::PlanProgress>,
    /// Goes up with the entries, the goal, the todos and the claims: what a lists pane reads.
    pub rev: u64,
}

impl RemotePort {
    pub fn absorb_replay(&mut self, replay: &Replay, entries: Vec<Entry>) {
        self.rev = self.rev.saturating_add(1);
        if replay.from == 0 {
            self.entries = entries;
            self.committed.clear();
        } else {
            self.entries.extend(entries);
        }
        self.leaf = replay.leaf.clone();
        self.goal = replay.goal.clone();
        if replay.todos.is_some() {
            self.todos = replay.todos.clone();
        }
    }

    pub fn commit(&mut self, entry: Entry, ancestors: Vec<Entry>) {
        self.rev = self.rev.saturating_add(1);
        self.committed.extend(ancestors);
        if !self.entries.iter().any(|seen| seen.id() == entry.id()) {
            self.leaf = Some(entry.id().to_owned());
        }
        self.committed.push(entry);
    }

    /// Every entry, abandoned branches included: `/tree` lists them all.
    fn every(&self) -> Vec<&Entry> {
        let replayed: std::collections::HashSet<&str> =
            self.entries.iter().map(Entry::id).collect();
        let live = self
            .committed
            .iter()
            .filter(|entry| !replayed.contains(entry.id()));
        self.entries.iter().chain(live).collect()
    }

    /// The leaf's ancestry, oldest first: what the transcript draws once
    /// [`RemotePort::pruned`] redrew it, so a cell is matched against this list.
    pub fn drawn(&self) -> Vec<&Entry> {
        let every = self.every();
        let by_id: std::collections::HashMap<&str, &Entry> =
            every.iter().map(|entry| (entry.id(), *entry)).collect();
        let collided = by_id.len() < every.len();
        let mut branch = Vec::new();
        let mut cursor = self.leaf.as_deref();
        while let Some(entry) = cursor.and_then(|id| by_id.get(id)) {
            // Invariant: a parent cycle in a damaged file ends the walk.
            if branch.len() == by_id.len() {
                break;
            }
            branch.push(*entry);
            cursor = entry.parent_id();
        }
        let broken = branch.last().is_some_and(|root| {
            root.parent_id().is_none()
                && every.first().is_some_and(|first| first.id() != root.id())
                && every
                    .iter()
                    .filter(|entry| entry.parent_id().is_none())
                    .count()
                    .saturating_sub(1)
                    > every.len().saturating_sub(branch.len()) / 2
        });
        if collided || broken {
            return every;
        }
        branch.reverse();
        branch
    }

    /// Incident: a replay sends every entry in the file, so a rewound turn was drawn again.
    /// The leaf's branch when the replay drew entries off it, else `None`.
    pub fn pruned(&self) -> Option<Vec<Entry>> {
        let branch = self.drawn();
        (branch.len() < self.every().len()).then(|| branch.into_iter().cloned().collect())
    }

    pub fn goal_record(&self) -> Option<yi_types::goal::Goal> {
        serde_json::from_value(self.goal.clone()?).ok()
    }

    pub fn set_goal(&mut self, goal: Option<Value>) {
        self.goal = goal;
        self.rev = self.rev.saturating_add(1);
    }

    pub fn set_todos(&mut self, todos: Option<TodoList>) {
        self.todos = todos;
        self.rev = self.rev.saturating_add(1);
    }

    pub fn set_claims(&mut self, claims: Vec<yi_types::todo::Claim>) {
        self.claims = claims;
        self.rev = self.rev.saturating_add(1);
    }

    pub fn set_plan(&mut self, plan: Option<yi_tui::hud::PlanProgress>) {
        self.plan = plan;
    }
}

impl SessionPort for RemotePort {
    fn history(&mut self) -> Answer {
        Answer::Later
    }

    fn entries(&mut self) -> Answer {
        Answer::now(Reply::Entries {
            entries: self.every().into_iter().cloned().collect(),
            leaf: self.leaf.clone(),
        })
    }

    fn rewind(&mut self, entry_id: &str) -> Answer {
        self.queue.push(PortRequest::Rewind(entry_id.to_owned()));
        Answer::Later
    }

    fn new_session(&mut self, _session_dir: &str, _cwd: &str) -> Answer {
        self.queue.push(PortRequest::New);
        Answer::Later
    }

    fn undo(&mut self, _cwd: &str) -> Answer {
        self.queue.push(PortRequest::Undo);
        Answer::Later
    }

    fn slash(&mut self, line: &str, _session_dir: &str, _cwd: &str) -> Answer {
        self.queue.push(PortRequest::Slash(line.to_owned()));
        Answer::Later
    }

    fn select(&mut self, model: Model, effort: Effort) -> Answer {
        self.queue
            .push(PortRequest::Select(Box::new(model), effort));
        Answer::Later
    }

    fn plan(&mut self) -> Answer {
        self.queue.push(PortRequest::Plan);
        Answer::Later
    }

    fn goal(&self) -> Option<GoalView> {
        goal_view(self.goal.as_ref()?)
    }

    fn todo_list(&self) -> Option<TodoList> {
        self.todos.clone()
    }

    fn plan_progress(&self) -> Option<yi_tui::hud::PlanProgress> {
        self.plan.clone()
    }

    fn claims(&self, _list_changed: bool) -> Option<Vec<yi_types::todo::Claim>> {
        Some(self.claims.clone())
    }
}

/// A `_yi/replay` frame's envelope; the entries decode separately so a bad one is counted.
#[derive(Debug, Clone)]
pub struct Replay {
    pub from: u64,
    /// The daemon's last frame of a replay: only this one is drawn, so a resume lands at the end.
    pub last: bool,
    pub leaf: Option<String>,
    pub name: Option<String>,
    pub goal: Option<Value>,
    pub todos: Option<TodoList>,
    pub context_window: Option<u64>,
    pub child: Option<String>,
    pub stats: Option<yi_types::wire::SessionStats>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub model: Option<(String, String)>,
    pub effort: Option<Effort>,
    pub context_window: Option<u64>,
    pub rewriter: Option<yi_types::config::RewriteLength>,
    pub suggester: bool,
    /// Every option as the worker sent it, which the settings page's Session tab lists.
    pub options: Vec<acp::SessionConfigOption>,
}

pub enum Decoded {
    Draft(yi_types::draft::AcpDraftChanged),
    Tests(Box<yi_types::testing::AcpTestsChanged>),
    Debug(Box<yi_types::debug::AcpDebugChanged>),
    Commit(yi_types::commit::CommitRun),
    Code(yi_types::acp_method::AcpLspChanged),
    Event {
        seq: EventSeq,
        child: Option<String>,
        event: Box<AgentEvent>,
    },
    Gap,
    Replay(Box<Replay>, Vec<Entry>),
    Goal(Option<Value>),
    Todo(Option<TodoList>),
    Claims(Vec<yi_types::todo::Claim>),
    Name(String),
    Plan(Option<yi_tui::hud::PlanProgress>),
    Config(Config),
    Child(Box<ChildUpdate>),
    Workdir {
        cwd: String,
        lane: Option<String>,
    },
    Notice(String),
    /// The root's worker was swapped for a new binary; the session resumes from the ledger.
    Replaced,
    Committed(Box<yi_types::acp::AcpCommitted>),
    Other,
}

pub struct Malformed;

fn string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

pub fn goal_view(value: &Value) -> Option<GoalView> {
    let objective = string(value.get("objective"))?;
    Some(GoalView {
        objective,
        status: string(value.get("status")).unwrap_or_default(),
        tokens_used: value.get("tokensUsed").and_then(Value::as_u64).unwrap_or(0),
        token_budget: value.get("tokenBudget").and_then(Value::as_u64),
    })
}

pub fn config_of(options: &[acp::SessionConfigOption]) -> Config {
    let mut config = Config {
        options: options.to_vec(),
        ..Config::default()
    };
    for option in options {
        let acp::SessionConfigKind::Select(select) = &option.kind else {
            continue;
        };
        let value: &str = &select.current_value.0;
        match &*option.config_id.0 {
            "model" => {
                config.model = value
                    .split_once('/')
                    .map(|(provider, id)| (provider.to_owned(), id.to_owned()));
            }
            "thought_level" => config.effort = value.parse().ok(),
            _ => {}
        }
    }
    config
}

/// `session/update` params; a `_`-prefixed kind is an extension, moved into its fields
/// directly rather than through the untagged enum, which buffers and copies the whole frame.
pub fn update_params(mut params: Value) -> Option<acp::UpdateSessionNotification> {
    let kind = params
        .pointer("/update/sessionUpdate")
        .and_then(Value::as_str);
    if !kind.is_some_and(|kind| kind.starts_with('_')) {
        return serde_json::from_value(params).ok();
    }
    let id = params.get_mut("sessionId")?.take();
    let update = params.get_mut("update")?.take();
    let (Value::String(session_id), Value::Object(mut fields)) = (id, update) else {
        return None;
    };
    let Value::String(session_update) = fields.remove("sessionUpdate")? else {
        return None;
    };
    Some(acp::UpdateSessionNotification::new(
        session_id,
        acp::SessionUpdate::Other(acp::OtherSessionUpdate::new(
            session_update,
            fields.into_iter().collect(),
        )),
    ))
}

pub fn decode(extension: acp::OtherSessionUpdate) -> Result<Decoded, Malformed> {
    let mut fields = extension.fields;
    match extension.session_update.as_str() {
        "_yi/event" => {
            let seq = fields.get("seq").and_then(Value::as_u64).ok_or(Malformed)?;
            let event = fields.remove("event").ok_or(Malformed)?;
            let event = serde_json::from_value::<AgentEvent>(event).map_err(|_| Malformed)?;
            Ok(Decoded::Event {
                seq: EventSeq(seq),
                child: string(fields.get("childId")),
                event: Box::new(event),
            })
        }
        "_yi/event_gap" => Ok(Decoded::Gap),
        "_yi/replay" => {
            let entries = fields.remove("entries").ok_or(Malformed)?;
            let entries = serde_json::from_value::<Vec<Entry>>(entries).map_err(|_| Malformed)?;
            let replay = Replay {
                from: fields.get("from").and_then(Value::as_u64).unwrap_or(0),
                last: fields.get("last").and_then(Value::as_bool).unwrap_or(true),
                leaf: string(fields.get("leafId")),
                name: string(fields.get("name")),
                goal: fields.remove("goal"),
                todos: fields
                    .remove("todos")
                    .and_then(|value| serde_json::from_value::<TodoList>(value).ok()),
                context_window: fields.get("contextWindow").and_then(Value::as_u64),
                child: string(fields.get("childId")),
                stats: fields
                    .remove("stats")
                    .and_then(|value| serde_json::from_value(value).ok()),
            };
            Ok(Decoded::Replay(Box::new(replay), entries))
        }
        "_yi/workdir" => Ok(Decoded::Workdir {
            cwd: string(fields.get("cwd")).ok_or(Malformed)?,
            lane: string(fields.get("lane")),
        }),
        "_yi/goal" => Ok(Decoded::Goal(fields.remove("goal"))),
        "_yi/todo" => {
            Ok(Decoded::Todo(fields.remove("list").and_then(|value| {
                serde_json::from_value::<TodoList>(value).ok()
            })))
        }
        "_yi/name" => Ok(Decoded::Name(string(fields.get("name")).ok_or(Malformed)?)),
        "_yi/claims" => Ok(Decoded::Claims(
            fields
                .remove("claims")
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default(),
        )),
        "_yi/plan_progress" => Ok(Decoded::Plan(fields.get("plan").and_then(|plan| {
            Some(yi_tui::hud::PlanProgress {
                done: usize::try_from(plan.get("done")?.as_u64()?).ok()?,
                total: usize::try_from(plan.get("total")?.as_u64()?).ok()?,
                running: plan
                    .get("running")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        }))),
        "_yi/config" => {
            let options = fields
                .remove("configOptions")
                .and_then(|value| {
                    serde_json::from_value::<Vec<acp::SessionConfigOption>>(value).ok()
                })
                .unwrap_or_default();
            let mut config = config_of(&options);
            config.context_window = fields.get("contextWindow").and_then(Value::as_u64);
            config.rewriter = fields
                .remove("rewriter")
                .and_then(|value| serde_json::from_value(value).ok());
            config.suggester = fields.get("suggester").and_then(Value::as_bool) == Some(true);
            Ok(Decoded::Config(config))
        }
        "_yi/committed" => serde_json::from_value::<yi_types::acp::AcpCommitted>(Value::Object(
            fields.into_iter().collect(),
        ))
        .map(|committed| Decoded::Committed(Box::new(committed)))
        .map_err(|_| Malformed),
        "_yi/notice" => Ok(Decoded::Notice(
            string(fields.get("text")).ok_or(Malformed)?,
        )),
        "_yi/worker_replaced" => Ok(Decoded::Replaced),
        yi_types::draft::DRAFT_CHANGED => {
            serde_json::from_value(Value::Object(fields.into_iter().collect()))
                .map(Decoded::Draft)
                .map_err(|_| Malformed)
        }
        yi_types::testing::TESTS_CHANGED => {
            serde_json::from_value(Value::Object(fields.into_iter().collect()))
                .map(|notice| Decoded::Tests(Box::new(notice)))
                .map_err(|_| Malformed)
        }
        yi_types::debug::DEBUG_CHANGED => {
            serde_json::from_value(Value::Object(fields.into_iter().collect()))
                .map(|changed| Decoded::Debug(Box::new(changed)))
                .map_err(|_| Malformed)
        }
        yi_types::commit::COMMIT_CHANGED => {
            serde_json::from_value(Value::Object(fields.into_iter().collect()))
                .map(Decoded::Commit)
                .map_err(|_| Malformed)
        }
        yi_types::acp_method::LSP_CHANGED => {
            serde_json::from_value(Value::Object(fields.into_iter().collect()))
                .map(Decoded::Code)
                .map_err(|_| Malformed)
        }
        "_yi/subagent_update" => {
            serde_json::from_value::<ChildUpdate>(Value::Object(fields.into_iter().collect()))
                .map(|child| Decoded::Child(Box::new(child)))
                .map_err(|_| Malformed)
        }
        _ => Ok(Decoded::Other),
    }
}

/// Only a transcript write spends a replay offset; config, workdir, goal and todo notes do not.
pub fn writes_transcript(update: &acp::SessionUpdate) -> bool {
    match update {
        acp::SessionUpdate::StateUpdate(_) | acp::SessionUpdate::UsageUpdate(_) => false,
        acp::SessionUpdate::Other(extension) => !matches!(
            extension.session_update.as_str(),
            "_yi/config"
                | "_yi/committed"
                | "_yi/workdir"
                | "_yi/goal"
                | "_yi/todo"
                | "_yi/notice"
                | "_yi/claims"
                | "_yi/plan_progress"
                | "_yi/name"
                | "_yi/worker_replaced"
                | yi_types::draft::DRAFT_CHANGED
                | yi_types::testing::TESTS_CHANGED
                | yi_types::debug::DEBUG_CHANGED
                | yi_types::commit::COMMIT_CHANGED
        ),
        _ => true,
    }
}

/// The wire option the chat's answer names: its own ids, and the nth of an always-choice's kind.
pub fn option_for(choice: AskChoice, options: &[acp::PermissionOption]) -> String {
    let nth = |kind: acp::PermissionOptionKind, index: usize| {
        options
            .iter()
            .filter(|option| option.kind == kind)
            .nth(index)
            .map(|option| option.option_id.0.to_string())
    };
    let wanted = match choice {
        AskChoice::AllowOnce => nth(acp::PermissionOptionKind::AllowOnce, 0),
        AskChoice::AllowAlways(index) => nth(acp::PermissionOptionKind::AllowAlways, index)
            .or_else(|| nth(acp::PermissionOptionKind::AllowAlways, 0))
            .or_else(|| nth(acp::PermissionOptionKind::AllowOnce, 0)),
        AskChoice::Reject => nth(acp::PermissionOptionKind::RejectOnce, 0),
    };
    wanted.unwrap_or_else(|| match choice {
        AskChoice::AllowOnce | AskChoice::AllowAlways(_) => "allow_once".to_owned(),
        AskChoice::Reject => "reject_once".to_owned(),
    })
}

pub fn grant_labels(options: &[acp::PermissionOption]) -> Vec<String> {
    options
        .iter()
        .filter(|option| option.kind == acp::PermissionOptionKind::AllowAlways)
        .filter_map(|option| option.name.strip_prefix("Always allow ").map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod todo_tests {
    use super::*;

    fn extension(
        kind: &str,
        fields: impl IntoIterator<Item = (String, Value)>,
    ) -> acp::OtherSessionUpdate {
        acp::OtherSessionUpdate::new(kind, fields.into_iter().collect())
    }

    #[test]
    fn a_todo_update_decodes_to_the_list_and_a_null_clears_it() -> Result<(), String> {
        let list = serde_json::json!({"phases": [{"name": "Tasks", "items": [{"label": "a", "state": "running"}]}]});
        let update = extension("_yi/todo", [("list".to_owned(), list)]);
        match decode(update).map_err(|_| "malformed".to_owned())? {
            Decoded::Todo(Some(list)) => assert_eq!(list.progress().open, 1),
            _ => return Err("not a todo update".to_owned()),
        }
        let cleared = extension("_yi/todo", [("list".to_owned(), Value::Null)]);
        assert!(matches!(
            decode(cleared).map_err(|_| "malformed".to_owned())?,
            Decoded::Todo(None)
        ));
        Ok(())
    }

    #[test]
    fn extension_params_move_into_fields_and_standard_kinds_still_parse() -> Result<(), String> {
        use serde_json::json;
        let replay = json!({"sessionId": "s1", "update": {
            "sessionUpdate": "_yi/replay", "entries": [], "from": 3, "leafId": "e9",
        }});
        let params = update_params(replay).ok_or("replay params")?;
        assert_eq!(&*params.session_id.0, "s1");
        let acp::SessionUpdate::Other(extension) = params.update else {
            return Err("not an extension".to_owned());
        };
        match decode(extension).map_err(|_| "malformed".to_owned())? {
            Decoded::Replay(replay, entries) => {
                assert_eq!((replay.from, replay.leaf.as_deref()), (3, Some("e9")));
                assert!(entries.is_empty());
            }
            _ => return Err("not a replay".to_owned()),
        }
        let state = json!({"sessionId": "s1", "update": {"sessionUpdate": "state_update", "state": "running"}});
        let params = update_params(state).ok_or("state params")?;
        assert!(matches!(params.update, acp::SessionUpdate::StateUpdate(_)));
        assert!(
            update_params(json!({"sessionId": "s1", "update": {"sessionUpdate": "_yi/x"}}))
                .is_some()
        );
        assert!(update_params(json!({"update": {"sessionUpdate": "_yi/x"}})).is_none());
        Ok(())
    }
}

#[cfg(test)]
mod ask_tests {
    use super::*;

    fn option(id: &str, name: &str, kind: acp::PermissionOptionKind) -> acp::PermissionOption {
        acp::PermissionOption::new(id, name, kind)
    }

    #[test]
    fn a_workdir_update_decodes_path_and_lane() {
        let update = acp::OtherSessionUpdate::new(
            "_yi/workdir",
            [
                (
                    "cwd".to_owned(),
                    serde_json::json!("/home/user/.yi/lanes/abc/1"),
                ),
                ("lane".to_owned(), serde_json::json!("project")),
            ]
            .into_iter()
            .collect(),
        );
        let decoded = decode(update);
        let named = matches!(
            decoded,
            Ok(Decoded::Workdir { ref cwd, ref lane })
                if cwd == "/home/user/.yi/lanes/abc/1"
                    && lane.as_deref() == Some("project")
        );
        assert!(named, "the update carries the lane path and its row label");
    }

    #[test]
    fn option_for_picks_the_nth_always_option_and_labels_it() {
        let options = vec![
            option(
                "allow_once",
                "Allow once",
                acp::PermissionOptionKind::AllowOnce,
            ),
            option(
                "allow_always",
                "Always allow edits under crates/tui/src",
                acp::PermissionOptionKind::AllowAlways,
            ),
            option(
                "allow_always_1",
                "Always allow edits anywhere in this tree",
                acp::PermissionOptionKind::AllowAlways,
            ),
            option(
                "reject_once",
                "Reject",
                acp::PermissionOptionKind::RejectOnce,
            ),
        ];
        assert_eq!(
            option_for(AskChoice::AllowAlways(1), &options),
            "allow_always_1"
        );
        assert_eq!(
            option_for(AskChoice::AllowAlways(0), &options),
            "allow_always"
        );
        assert_eq!(
            option_for(AskChoice::AllowAlways(9), &options),
            "allow_always",
            "a grant the worker never offered falls back to the narrowest one"
        );
        assert_eq!(option_for(AskChoice::Reject, &options), "reject_once");
        assert_eq!(
            grant_labels(&options),
            ["edits under crates/tui/src", "edits anywhere in this tree"]
        );
    }
}

#[cfg(test)]
mod branch_tests {
    use super::*;

    fn model_change(id: &str, parent: Option<&str>) -> Entry {
        Entry::ModelChange {
            id: id.to_owned(),
            provider: "faux".to_owned(),
            model_id: "faux-1".to_owned(),
            parent_id: parent.map(str::to_owned),
            seq: 0,
            timestamp: 0,
        }
    }

    #[test]
    fn a_session_without_parent_ids_draws_every_entry() {
        let port = RemotePort {
            entries: vec![
                model_change("a", None),
                model_change("b", None),
                model_change("c", None),
            ],
            leaf: Some("c".to_owned()),
            ..Default::default()
        };
        let drawn: Vec<&str> = port.drawn().into_iter().map(Entry::id).collect();
        assert_eq!(drawn, ["a", "b", "c"]);
        assert!(port.pruned().is_none());
    }

    #[test]
    fn a_new_root_after_rewind_draws_only_its_branch() {
        let mut port = RemotePort {
            entries: vec![
                model_change("a", None),
                model_change("b", Some("a")),
                model_change("c", None),
            ],
            leaf: Some("c".to_owned()),
            ..Default::default()
        };
        let drawn: Vec<&str> = port.drawn().into_iter().map(Entry::id).collect();
        assert_eq!(drawn, ["c"]);
        port.entries.push(model_change("d", Some("c")));
        port.leaf = Some("d".to_owned());
        let drawn: Vec<&str> = port.drawn().into_iter().map(Entry::id).collect();
        assert_eq!(drawn, ["c", "d"]);
        let pruned = port.pruned().unwrap_or_default();
        assert_eq!(pruned.iter().map(Entry::id).collect::<Vec<_>>(), ["c", "d"]);
        port.entries = vec![
            model_change("a", None),
            model_change("b", None),
            model_change("c", Some("b")),
            model_change("d", None),
        ];
        let drawn: Vec<&str> = port.drawn().into_iter().map(Entry::id).collect();
        assert_eq!(drawn, ["a", "b", "c", "d"]);
        port.entries = vec![
            model_change("a", None),
            model_change("b", Some("a")),
            model_change("b", Some("b")),
        ];
        port.leaf = Some("b".to_owned());
        let drawn: Vec<&str> = port.drawn().into_iter().map(Entry::id).collect();
        assert_eq!(drawn, ["a", "b", "b"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a resume painted from the top: a frame the daemon is still streaming must keep
    /// its `last: false`, so the console buffers it instead of drawing every chunk.
    #[test]
    fn a_streaming_replay_frame_keeps_its_last_marker() -> Result<(), String> {
        let update: acp::SessionUpdate = serde_json::from_value(serde_json::json!({
            "sessionUpdate": "_yi/replay",
            "entries": [],
            "from": 0,
            "last": false
        }))
        .map_err(|error| error.to_string())?;
        let acp::SessionUpdate::Other(extension) = update else {
            return Err("a replay is an extension update".to_owned());
        };
        let Decoded::Replay(replay, entries) =
            decode(extension).map_err(|_| "malformed".to_owned())?
        else {
            return Err("a replay decodes as one".to_owned());
        };
        assert!(!replay.last, "a streaming frame is not the last");
        assert!(entries.is_empty());
        Ok(())
    }
}
