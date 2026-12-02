use std::sync::{Arc, Mutex};

use yi_types::message::{AgentMessage, Attribution, Content, StopReason, UserContent};
use yi_types::model::{ForcedTool, ToolChoice};
use yi_types::plan::doc::{BlockedOn, TodoState, TodoStateName};
use yi_types::todo::{RowCheck, TodoInterceptRecord, TodoList};

use super::{TodoStore, text, tool};
use crate::goal::StoreHandle;
use crate::plan::loop_coupling::gate::eager_init;
use crate::session::{AgentSession, InterceptStopFn, PromptChoiceFn, TurnCoupling, TurnObserveFn};
use crate::spec::SpecHandle;

type EnvironmentHandle = Arc<dyn Fn() -> Option<String> + Send + Sync>;

fn printed_facts(printed: &EnvironmentHandle) -> String {
    printed()
        .map(|block| crate::environment::printed_facts(&block))
        .unwrap_or_default()
}

pub const NUDGE_CUSTOM_TYPE: &str = "todo_nudge";
pub const PRELUDE_CUSTOM_TYPE: &str = "todo_prelude";
pub const INTERCEPT_CUSTOM_TYPE: &str = "todo_intercept";

pub mod gate {
    pub const NUDGE_WORK: u32 = 12;
    pub const QUIET_TURNS: u32 = 3;
    pub const FIRST_LIST_WORK: u32 = 3;
    pub const NUDGE_CAP_PER_CYCLE: u32 = 2;
    pub const INTERCEPT_CAP_PER_CYCLE: u32 = 6;
    pub const EMPTY_STOP_CAP: u32 = 3;
    pub const LADDER_TOP: u8 = 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eager {
    Off,
    Prelude,
    Force,
}

#[derive(Debug, Default, Clone)]
pub struct Cycle {
    pub work: u32,
    pub nudges: u32,
    pub rung: u8,
    pub last_fingerprint: Option<String>,
    pub intercepts: u32,
    pub empties: u32,
    pub first_listed: bool,
    pub unsourced: bool,
    pub awaiting_unsourced: bool,
    pub quiet_turns: u32,
    pub closed_nudged: Option<String>,
    pub prompt_claims_impossible: bool,
    pub impossible: bool,
    pub artifact: bool,
    pub drive_inserted: bool,
    pub spec_refusals: std::collections::BTreeMap<crate::spec::gate::Reason, u8>,
}

impl Cycle {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn work(&mut self, landed: u32) -> bool {
        let levers = crate::levers::get();
        self.work = self.work.saturating_add(landed);
        if self.work >= levers.todo_nudge_work && self.nudges < levers.todo_nudge_cap {
            self.nudges = self.nudges.saturating_add(1);
            self.work = 0;
            return true;
        }
        false
    }

    pub fn touched(&mut self) {
        self.work = 0;
    }

    /// A closed list and three turns that changed nothing earn one nudge per closed set.
    pub fn quiet(&mut self, quiet: bool, closed_key: &str) -> bool {
        self.quiet_turns = if quiet {
            self.quiet_turns.saturating_add(1)
        } else {
            0
        };
        if self.quiet_turns < crate::levers::get().todo_quiet_turns
            || self.closed_nudged.as_deref() == Some(closed_key)
        {
            return false;
        }
        self.closed_nudged = Some(closed_key.to_owned());
        self.quiet_turns = 0;
        true
    }

    pub fn first_list(&mut self, landed: u32) -> bool {
        self.work = self.work.saturating_add(landed);
        if self.first_listed || self.work < crate::levers::get().todo_first_list_work {
            return false;
        }
        self.first_listed = true;
        self.work = 0;
        true
    }

    pub fn intercept(&mut self, fingerprint: &str) -> Option<u8> {
        if self.intercepts >= crate::levers::get().todo_intercept_cap {
            return None;
        }
        let unchanged = self.last_fingerprint.as_deref() == Some(fingerprint);
        let next = if unchanged {
            self.rung.saturating_add(1)
        } else {
            1
        };
        if next > gate::LADDER_TOP {
            return None;
        }
        self.rung = next;
        self.last_fingerprint = Some(fingerprint.to_owned());
        self.intercepts = self.intercepts.saturating_add(1);
        Some(self.rung)
    }

    pub fn empty_stop(&mut self) -> bool {
        if self.empties >= crate::levers::get().todo_empty_stop_cap {
            return false;
        }
        self.empties = self.empties.saturating_add(1);
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopPosture {
    Continue,
    Ask,
    Cadence,
    Quiet,
}

pub fn stop_posture(list: &TodoList, children_running: bool) -> StopPosture {
    if children_running || super::mirror::plan_of(list).is_some() {
        return StopPosture::Quiet;
    }
    let mut open = false;
    let mut cadence = false;
    for item in list.items() {
        match &item.state {
            TodoState::Blocked { on, .. } => match on {
                BlockedOn::User => return StopPosture::Ask,
                BlockedOn::Child(_) => return StopPosture::Quiet,
                BlockedOn::Channel { .. } | BlockedOn::Watch(_) => {}
                BlockedOn::External { .. } | BlockedOn::Other(_) => cadence = true,
            },
            TodoState::Pending | TodoState::Running { .. } => open = true,
            TodoState::Done { .. }
            | TodoState::Failed { .. }
            | TodoState::Abandoned
            | TodoState::Other(_) => {}
        }
    }
    if open {
        StopPosture::Continue
    } else if cadence {
        StopPosture::Cadence
    } else {
        StopPosture::Quiet
    }
}

pub fn custom(custom_type: &str, text: String, display: bool) -> AgentMessage {
    AgentMessage::Custom {
        custom_type: custom_type.to_owned(),
        content: UserContent::Text(text),
        display,
        details: None,
        timestamp: yi_session::now_ms(),
    }
}

fn open_moves(list: &TodoList) -> String {
    let mut lines = Vec::new();
    for item in list.items().filter(|item| !item.state.is_terminal()) {
        let name = text::name(item);
        let moves = match item.state {
            TodoState::Running { .. } if super::done::is_drive(item) => format!(
                "done {name} evidence=`<the program's output>` once a picture of it is in · block {name} on user note=<what would unblock it> · drop {name} reason=<why it has no surface>"
            ),
            TodoState::Running { .. } => format!(
                "done {name} evidence=`<command>` <output line> · block {name} on user note=<what would unblock it> · drop {name} reason=<why>"
            ),
            TodoState::Pending => format!("start {name} · drop {name} reason=<why>"),
            _ => format!("unblock {name} · drop {name} reason=<why>"),
        };
        let state = TodoStateName::of(&item.state);
        lines.push(format!("- [{state}] {}: {moves}", item.label));
    }
    lines.join("\n")
}

pub fn prelude_text(list: &TodoList) -> String {
    let open = list.progress().open.saturating_add(list.progress().blocked);
    if open == 0 {
        return "Before substantive work, write the todo list yourself: one `init` (phases and items) or `set` (a checklist), in your own words, covering what this request needs plus investigation and verification, in the same message as your first reads. Nothing was written for you; the list holds only what you put in it. A pasted document, log or output is context, not a checklist: take from it only what the request asks for. Then continue.".to_owned();
    }
    format!(
        "The todo list still holds {open} open item(s) from before. Reconcile first: `drop` with a reason what no longer applies, keep what does, and `append` this request's items; then continue.\n{}",
        text::checklist(list).join("\n")
    )
}

pub fn first_list_text() -> String {
    format!(
        "{} changes have landed with no todo list. `init` the list naming what remains, batched with your next call.",
        crate::levers::get().todo_first_list_work
    )
}

pub const CLOSED_LIST_TEXT: &str = "Every item is done and nothing has changed for three turns. Either `append` what remains and `start` it, or call `answer`; call no other tools.";

pub const IMPOSSIBLE_WORDS: [&str; 7] = [
    "not feasible",
    "infeasible",
    "cannot be done",
    "impossible",
    "no valid",
    "no route",
    "no solution",
];

pub const IMPOSSIBLE_TEXT: &str = "Name each constraint you assumed that the task did not state, and relax each one once before reporting that it cannot be done.";

/// Incident: a bare substring test read "no validation errors" as "no valid", so an answer that
/// named a passing check earned the impossibility re-drive.
pub fn claims_impossible(text: &str) -> bool {
    let lower = text.to_lowercase();
    IMPOSSIBLE_WORDS.iter().any(|word| {
        lower
            .match_indices(word)
            .any(|(at, _)| bounded(&lower, at, word))
    })
}

/// The phrase stands alone, a plural ending aside: no letter or digit of another word touches it.
fn bounded(lower: &str, at: usize, word: &str) -> bool {
    let before = lower.get(..at).and_then(|head| head.chars().next_back());
    let tail = lower.get(at.saturating_add(word.len())..).unwrap_or("");
    let after = (tail.strip_prefix("es"))
        .or_else(|| tail.strip_prefix('s'))
        .unwrap_or(tail)
        .chars()
        .next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

const QUIET_TOOLS: [&str; 5] = ["read", "grep", "glob", "todo", "get_context"];

/// A turn is quiet when every call reads: the read tools, or bash the gate proves safe.
pub(crate) fn quiet_call(tool_name: &str, command: Option<&str>) -> bool {
    match tool_name {
        "bash" => command.is_some_and(|command| !mutating_command(command)),
        name => QUIET_TOOLS.contains(&name),
    }
}

pub fn quiet_turn(message: &AgentMessage, results: &[AgentMessage]) -> bool {
    let commands = commands_of(message);
    let mut any = false;
    for result in results {
        let AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            ..
        } = result
        else {
            continue;
        };
        any = true;
        let command = commands
            .iter()
            .find(|(id, _)| id == tool_call_id)
            .map(|(_, command)| command.as_str());
        if !quiet_call(tool_name, command) {
            return false;
        }
    }
    any
}

const DATA_EXTENSIONS: [&str; 6] = ["txt", "json", "csv", "md", "yaml", "xml"];

pub(crate) fn data_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| DATA_EXTENSIONS.contains(&extension))
}

/// Numerals with three or more significant digits, decimals included, not inside a word.
pub fn figures_of(text: &str) -> Vec<String> {
    let bound = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'));
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let start = at;
        let mut digits = 0_usize;
        let mut dots = 0_usize;
        while let Some(&c) = chars.get(at) {
            if c.is_ascii_digit() {
                digits = digits.saturating_add(1);
            } else if c == '.'
                && dots == 0
                && chars
                    .get(at.saturating_add(1))
                    .is_some_and(char::is_ascii_digit)
            {
                dots = 1;
            } else {
                break;
            }
            at = at.saturating_add(1);
        }
        if digits >= 3
            && at > start
            && bound(start.checked_sub(1).and_then(|i| chars.get(i).copied()))
            && bound(chars.get(at).copied())
        {
            let figure: String = chars.get(start..at).unwrap_or_default().iter().collect();
            if !out.contains(&figure) {
                out.push(figure);
            }
        }
        at = at.saturating_add(1);
    }
    out
}

/// Figures written to data files this prompt cycle that no tool result, user message or
/// environment fact the host printed shows.
fn artifact_figures(
    history: &super::claims::History,
    printed: &EnvironmentHandle,
) -> Vec<(String, Vec<String>)> {
    let mut seen = history.seen().to_owned();
    if !history.written().is_empty() {
        seen.push_str(&printed_facts(printed));
    }
    history
        .written()
        .iter()
        .filter(|(path, _)| history.names(path))
        .filter_map(|(path, body)| {
            let figures: Vec<String> = figures_of(body)
                .into_iter()
                .filter(|figure| !seen.contains(figure.as_str()))
                .collect();
            (!figures.is_empty()).then_some((path.clone(), figures))
        })
        .collect()
}

pub fn artifact_text(path: &str, figures: &[String]) -> String {
    format!(
        "The file {path} carries numbers no tool result produced: {}. Compute each in a tool and paste its output, or remove it.",
        figures.join(", ")
    )
}

pub fn nudge_text(list: &TodoList) -> String {
    format!(
        "Work has landed since the todo list last moved. Step what you finished (`done` with its evidence), `start` what you are on, and batch the op with your next real call.\n{}",
        open_moves(list)
    )
}

const ASK_USER: &str =
    "If you are waiting on the user, `block` the item on user and ask in the same message.";

pub fn intercept_text(rung: u8, list: &TodoList) -> String {
    let moves = open_moves(list);
    let reds: Vec<String> = (list.items())
        .filter(|item| !item.state.is_terminal())
        .filter_map(|item| {
            let check = RowCheck::of(item)?;
            (!check.last.is_green()).then(|| format!("still red: {}", check.command))
        })
        .collect();
    let still = if reds.is_empty() {
        String::new()
    } else {
        format!("\n{}", reds.join("\n"))
    };
    let base = match rung {
        1 => format!(
            "Open todos remain. Continue the running item, or move each open item to the state that is true: done with its evidence, blocked with what would unblock it, dropped with a reason. {ASK_USER}\n{moves}"
        ),
        2 => format!(
            "No todo moved since the last refusal. A clean stop needs every open item done, blocked on someone else with the blocker named, or dropped with a reason. {ASK_USER}\n{moves}"
        ),
        _ => format!(
            "The turn ends now. Call `answer`, naming each open item and why it is not done; call no other tools.\n{moves}"
        ),
    };
    format!("{base}{still}")
}

/// Digit runs of three or more outside closed code spans with no word character, dot or slash on
/// either side: the same numerals the session miner's `count_claim` reads, so the two agree.
pub fn numbers_of(text: &str) -> Vec<String> {
    let bound = |c: Option<char>| {
        c.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '/'))
    };
    let parts: Vec<&str> = text.split('`').collect();
    let last = parts.len().saturating_sub(1);
    let prose: Vec<&str> = (parts.iter().enumerate())
        .filter(|(index, _)| index % 2 == 0 || *index == last)
        .map(|(_, part)| *part)
        .collect();
    let chars: Vec<char> = prose.join(" ").chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let start = at;
        while chars.get(at).is_some_and(char::is_ascii_digit) {
            at = at.saturating_add(1);
        }
        let run = at.saturating_sub(start);
        if run >= 3
            && bound(start.checked_sub(1).and_then(|i| chars.get(i).copied()))
            && bound(chars.get(at).copied())
        {
            let number: String = chars.get(start..at).unwrap_or_default().iter().collect();
            if !out.contains(&number) {
                out.push(number);
            }
        }
        at = at.saturating_add(1);
    }
    out
}

fn seen_text(history: &super::claims::History, printed: &EnvironmentHandle) -> String {
    format!("{}{}", history.seen(), printed_facts(printed))
}

pub fn unsourced(text: &str, seen: &str) -> Vec<String> {
    numbers_of(text)
        .into_iter()
        .filter(|number| !seen.contains(number.as_str()))
        .collect()
}

pub fn unsourced_text(numbers: &[String]) -> String {
    format!(
        "These numbers appear in no tool result or user message: {}. If one is wrong or unmeasured, compute it in a tool and correct only that number in the draft. If each is a name, a path or an id, submit the draft unchanged.",
        numbers.join(", ")
    )
}

pub const EMPTY_STOP_TEXT: &str =
    "The turn produced no output. Call `answer` with the final answer, or make the next tool call.";

pub const DONE_BLOCKED_TEXT: &str = "An item is still blocked, so this reply cannot open with Done. Open it with Problem: or Ready: and name what the item waits on.";

fn says_done(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_err()
        && crate::session::StatusLine::of(text) == Some(crate::session::StatusLine::Done)
}

fn text_of(message: &AgentMessage) -> String {
    let AgentMessage::Assistant { content, .. } = message else {
        return String::new();
    };
    yi_types::message::join_text(content, "\n")
}

fn is_terminal(message: &AgentMessage) -> bool {
    let AgentMessage::Assistant { stop_reason, .. } = message else {
        return true;
    };
    matches!(
        stop_reason,
        StopReason::Error | StopReason::Aborted | StopReason::Length | StopReason::Deferred
    )
}

fn called(results: &[AgentMessage], name: &str) -> bool {
    results.iter().any(
        |result| matches!(result, AgentMessage::ToolResult { tool_name, .. } if tool_name == name),
    )
}

pub(crate) fn commands_of(message: &AgentMessage) -> Vec<(String, String)> {
    let AgentMessage::Assistant { content, .. } = message else {
        return Vec::new();
    };
    content
        .iter()
        .filter_map(|block| match block {
            Content::ToolCall {
                id,
                name,
                arguments,
                ..
            } if name == "bash" => arguments
                .get("command")
                .and_then(serde_json::Value::as_str)
                .map(|command| (id.clone(), command.to_owned())),
            _ => None,
        })
        .collect()
}

fn mutating_command(command: &str) -> bool {
    !matches!(
        yi_permission::verdict(command),
        yi_permission::Verdict::Allow
    )
}

/// One call's share of the landed count: an edit or write lands, a bash lands when its command
/// mutates, a todo call touches the list; the model's calls and a cell's are counted alike.
fn count_call(tool: &str, mutating: bool, (landed, todo_touched): (&mut u32, &mut bool)) {
    match tool {
        tool::NAME => *todo_touched = true,
        "edit" | "write" => *landed = landed.saturating_add(1),
        "bash" if mutating => *landed = landed.saturating_add(1),
        _ => {}
    }
}

pub fn landed(message: &AgentMessage, results: &[AgentMessage]) -> (u32, bool) {
    let commands = commands_of(message);
    let labelled = crate::ride::labelled(message);
    let mut landed = 0_u32;
    let mut todo_touched = false;
    for result in results {
        let AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            is_error,
            details,
            ..
        } = result
        else {
            continue;
        };
        // A cell that raised after its edits still made them: each row carries its own `ok`.
        // A row that outlived its cell was started by an earlier turn, so this one is not credited.
        for call in yi_context::nested_calls(details.as_ref())
            .iter()
            .filter(|call| call.ok && !call.outlived)
        {
            let ran = call.command.as_deref().is_some_and(mutating_command);
            count_call(&call.tool, ran, (&mut landed, &mut todo_touched));
        }
        if yi_types::event::shown_failed(
            *is_error,
            details.as_ref().unwrap_or(&serde_json::Value::Null),
        ) {
            continue;
        }
        let ran =
            (commands.iter()).any(|(id, command)| id == tool_call_id && mutating_command(command));
        count_call(tool_name, ran, (&mut landed, &mut todo_touched));
        todo_touched |= labelled.contains(&tool_call_id.as_str());
    }
    (landed, todo_touched)
}

pub struct Options {
    pub eager: Eager,
    pub children_running: Arc<dyn Fn() -> bool + Send + Sync>,
    pub inner: Option<TurnCoupling>,
    /// `--deadline`'s length: the spec rule's one exit other than a refusal.
    pub deadline: Option<std::time::Duration>,
    /// A root session gets the drive row; a child's work reaches a person through its parent.
    pub drive: Option<Own>,
}

/// Where the session keeps files of its own: patching its held answer draft is not work to drive.
pub struct Own {
    pub cwd: std::path::PathBuf,
    pub spills: std::path::PathBuf,
}

fn own_edits(snapshot: &yi_loop::TurnSnapshot, own: &Own) -> u32 {
    let AgentMessage::Assistant { content, .. } = snapshot.message else {
        return 0;
    };
    let landed = |call: &str| {
        (snapshot.tool_results.iter()).any(|result| {
            matches!(result, AgentMessage::ToolResult { tool_call_id, is_error: false, .. } if tool_call_id == call)
        })
    };
    let mine = |name: &str, arguments: &serde_json::Map<String, serde_json::Value>| {
        let text = |key: &str| arguments.get(key).and_then(serde_json::Value::as_str);
        let paths: Vec<String> = match (name, text("path"), text("patch")) {
            ("write" | "edit", Some(path), _) => vec![path.to_owned()],
            ("edit", None, Some(patch)) => (yi_tools::hashline::input::Patch::parse(patch, None))
                .map(|patch| {
                    patch
                        .sections
                        .into_iter()
                        .map(|section| section.path)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let inside = |path: &String| own.cwd.join(path).starts_with(&own.spills);
        !paths.is_empty() && paths.iter().all(inside)
    };
    let count = (content.iter())
        .filter(|block| {
            matches!(block, Content::ToolCall { id, name, arguments, .. } if landed(id) && mine(name, arguments))
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn drive_turn(
    todos: &TodoStore,
    cycle: &mut Cycle,
    own: Option<&Own>,
    snapshot: &yi_loop::TurnSnapshot,
    landed: u32,
) -> Option<String> {
    let project = own.is_some_and(|own| landed > own_edits(snapshot, own));
    super::done::insert_drive(todos, project, &mut cycle.drive_inserted)
}

/// The ladder's last rung: the family reads its typed signal as `stuck`.
const LET_GO: &str = "let go";

fn record_intercept(store: &StoreHandle, rung: u8, reason: &str, fingerprint: &str, total: u32) {
    let Some(session) = store() else {
        return;
    };
    let mut extra = serde_json::Map::new();
    if reason == LET_GO {
        let signal = yi_types::subagent::LoopSignal::LetGo;
        extra.insert("signal".to_owned(), serde_json::json!(signal));
    }
    let record = TodoInterceptRecord {
        at: yi_session::now_ms(),
        rung,
        reason: reason.to_owned(),
        fingerprint: fingerprint.to_owned(),
        cycle_total: total,
        extra,
    };
    let _a_ledger_write_never_fails_a_turn =
        yi_session::lock_session(&session).append_custom_record(&record);
}

fn rehydrate(store: &StoreHandle) -> Cycle {
    let mut cycle = Cycle::default();
    let Some(session) = store() else {
        return cycle;
    };
    let newest = yi_session::lock_session(&session)
        .custom_records::<TodoInterceptRecord>(yi_session::EntryOrder::NewestFirst, Some(1));
    if let Some(record) = newest.into_iter().next() {
        cycle.intercepts = record.cycle_total;
        cycle.rung = record.rung;
        cycle.last_fingerprint = Some(record.fingerprint);
    }
    cycle
}

/// The three claims a clean stop can make that the record does not support, each sent
/// back once per prompt: impossibility the task never named, a figure in an answer file
/// no tool produced, a number in the text no result shows.
fn claim_redrive(
    cycle: &mut Cycle,
    todos: &TodoStore,
    store: &StoreHandle,
    printed: &EnvironmentHandle,
    text: &str,
) -> Option<AgentMessage> {
    let fingerprint = todos.list().fingerprint();
    if !cycle.impossible && !cycle.prompt_claims_impossible && claims_impossible(text) {
        cycle.impossible = true;
        record_intercept(store, 0, "impossible", &fingerprint, cycle.intercepts);
        return Some(custom(
            INTERCEPT_CUSTOM_TYPE,
            IMPOSSIBLE_TEXT.to_owned(),
            false,
        ));
    }
    let mut history = todos.history.lock().ok();
    if let (Some(session), Some(history)) = (store(), history.as_deref_mut()) {
        let _ = history.claims_cached(&todos.list(), &session, todos.touched());
    }
    if !cycle.artifact
        && let Some(history) = history.as_deref()
        && let Some((path, figures)) = artifact_figures(history, printed).into_iter().next()
    {
        cycle.artifact = true;
        record_intercept(store, 0, "artifact", &fingerprint, cycle.intercepts);
        return Some(custom(
            INTERCEPT_CUSTOM_TYPE,
            artifact_text(&path, &figures),
            false,
        ));
    }
    if !cycle.unsourced && !numbers_of(text).is_empty() {
        let seen = history
            .as_deref()
            .map(|history| seen_text(history, printed))
            .unwrap_or_default();
        let numbers = unsourced(text, &seen);
        if !numbers.is_empty() {
            cycle.unsourced = true;
            cycle.awaiting_unsourced = true;
            record_intercept(store, 0, "unsourced", &fingerprint, cycle.intercepts);
            return Some(custom(
                INTERCEPT_CUSTOM_TYPE,
                unsourced_text(&numbers),
                false,
            ));
        }
    }
    None
}

/// A request that enumerates items names requirements whether or not it says so: the fact is
/// recorded before the model can claim the work, so the stop can refuse a spec that never came.
fn spec_prelude(spec: &SpecHandle, text: &str, deliver: &Arc<dyn Fn(AgentMessage) + Send + Sync>) {
    let Some(store) = spec() else {
        return;
    };
    if store.spec().is_some() {
        return;
    }
    let enumerated = crate::spec::enumerated_count(text);
    if enumerated < crate::plan::loop_coupling::gate::ENUMERATED_ITEMS_MIN {
        return;
    }
    store.note_request(enumerated);
    deliver(custom(
        crate::spec::SPEC_PRELUDE_TYPE,
        crate::spec::prelude_text(text, None),
        false,
    ));
}

/// The spec gate owns the stop when a spec exists: a refusal names every red id with the
/// check's own line, and past the cap with no clock the same refusal waives and says so.
fn spec_stop(
    cycle: &mut Cycle,
    todos: &TodoStore,
    store: &StoreHandle,
    spec: Option<Arc<crate::spec::SpecStore>>,
    left: Option<std::time::Duration>,
) -> Option<AgentMessage> {
    let spec = spec?;
    match crate::spec::gate::judge(&spec, left) {
        crate::spec::gate::Verdict::Pass => None,
        crate::spec::gate::Verdict::Refuse { reason, text } => {
            let count = cycle.spec_refusals.entry(reason).or_insert(0);
            *count = count.saturating_add(1);
            let fingerprint = todos.list().fingerprint();
            if left.is_none() && *count > crate::spec::gate::REFUSAL_CAP {
                record_intercept(
                    store,
                    cycle.rung,
                    crate::spec::gate::WAIVED,
                    &fingerprint,
                    cycle.intercepts,
                );
                return None;
            }
            record_intercept(
                store,
                cycle.rung,
                reason.as_str(),
                &fingerprint,
                cycle.intercepts,
            );
            Some(custom(INTERCEPT_CUSTOM_TYPE, text, false))
        }
    }
}

fn prompt_hook(
    cycle: Arc<Mutex<Cycle>>,
    todos: Arc<TodoStore>,
    deliver: Arc<dyn Fn(AgentMessage) + Send + Sync>,
    inner: Option<Arc<PromptChoiceFn>>,
    eager: Eager,
    spec: SpecHandle,
) -> Arc<PromptChoiceFn> {
    Arc::new(move |prompt: &AgentMessage| {
        if let Ok(mut cycle) = cycle.lock() {
            cycle.reset();
        }
        let AgentMessage::User {
            content: UserContent::Text(text),
            attribution: Attribution::User,
            ..
        } = prompt
        else {
            return inner.as_ref().and_then(|inner| inner(prompt));
        };
        if let Ok(mut history) = todos.history.lock() {
            history.start_prompt();
        }
        if let Ok(mut cycle) = cycle.lock() {
            cycle.prompt_claims_impossible = claims_impossible(text);
        }
        todos.resync();
        spec_prelude(&spec, text, &deliver);
        let list = todos.list();
        let open = list.progress().open.saturating_add(list.progress().blocked) > 0;
        let mirrored = super::mirror::plan_of(&list).is_some();
        if eager == Eager::Off || mirrored || (!open && !eager_init(text)) {
            return inner.as_ref().and_then(|inner| inner(prompt));
        }
        deliver(custom(PRELUDE_CUSTOM_TYPE, prelude_text(&list), false));
        if eager == Eager::Force && !open {
            return ForcedTool::new(tool::NAME).ok().map(ToolChoice::Tool);
        }
        inner.as_ref().and_then(|inner| inner(prompt))
    })
}

pub fn coupling(session: &AgentSession, todos: Arc<TodoStore>, options: Options) -> TurnCoupling {
    let Options {
        eager,
        children_running,
        inner,
        deadline,
        drive: own,
    } = options;
    let spec = session.spec_handle();
    let started = std::time::Instant::now();
    let left = move || deadline.map(|total| total.saturating_sub(started.elapsed()));
    let store = session.store_handle();
    let printed = session.environment_handle();
    let cycle = Arc::new(Mutex::new(rehydrate(&store)));
    let deliver = session.advisory_hook();

    let on_prompt: Arc<PromptChoiceFn> = prompt_hook(
        Arc::clone(&cycle),
        Arc::clone(&todos),
        Arc::clone(&deliver),
        inner.as_ref().map(|inner| Arc::clone(&inner.on_prompt)),
        eager,
        Arc::clone(&spec),
    );

    let on_turn: Arc<TurnObserveFn> = {
        let cycle = Arc::clone(&cycle);
        let todos = Arc::clone(&todos);
        let deliver = Arc::clone(&deliver);
        let inner = inner.as_ref().map(|inner| Arc::clone(&inner.on_turn));
        Arc::new(move |snapshot: &yi_loop::TurnSnapshot| {
            if let Some(inner) = &inner {
                inner(snapshot);
            }
            let (landed, touched) = landed(snapshot.message, snapshot.tool_results);
            let Ok(mut cycle) = cycle.lock() else {
                return;
            };
            if let Some(note) = drive_turn(&todos, &mut cycle, own.as_ref(), snapshot, landed) {
                deliver(custom(NUDGE_CUSTOM_TYPE, note, false));
            }
            if touched {
                cycle.touched();
                return;
            }
            let list = todos.list();
            if super::mirror::plan_of(&list).is_some() {
                return;
            }
            let progress = list.progress();
            if progress.total > 0 && progress.open.saturating_add(progress.blocked) == 0 {
                let quiet = quiet_turn(snapshot.message, snapshot.tool_results);
                let key = format!("{}/{}", progress.done, progress.total);
                if cycle.quiet(quiet, &key) {
                    deliver(custom(
                        NUDGE_CUSTOM_TYPE,
                        CLOSED_LIST_TEXT.to_owned(),
                        false,
                    ));
                }
                return;
            }
            if landed == 0 {
                return;
            }
            if list.progress().total == 0 {
                if cycle.first_list(landed) {
                    deliver(custom(NUDGE_CUSTOM_TYPE, first_list_text(), false));
                }
            } else if list.progress().open > 0 && cycle.work(landed) {
                deliver(custom(NUDGE_CUSTOM_TYPE, nudge_text(&list), false));
            }
        })
    };

    let intercept_stop: Arc<InterceptStopFn> = {
        let cycle = Arc::clone(&cycle);
        let todos = Arc::clone(&todos);
        let inner = inner
            .as_ref()
            .map(|inner| Arc::clone(&inner.intercept_stop));
        Arc::new(move |snapshot: &yi_loop::TurnSnapshot| {
            let acked =
                (cycle.lock().ok()).is_some_and(|mut c| std::mem::take(&mut c.awaiting_unsourced));
            if is_terminal(snapshot.message) {
                return None;
            }
            if called(snapshot.tool_results, "ask_user") {
                return inner.as_ref().and_then(|inner| inner(snapshot));
            }
            let Ok(mut cycle) = cycle.lock() else {
                return None;
            };
            let text = text_of(snapshot.message);
            if text.trim().is_empty() {
                if acked {
                    return None;
                }
                if cycle.empty_stop() {
                    return Some(custom(
                        INTERCEPT_CUSTOM_TYPE,
                        EMPTY_STOP_TEXT.to_owned(),
                        false,
                    ));
                }
                return None;
            }
            if let Some(message) = claim_redrive(&mut cycle, &todos, &store, &printed, &text) {
                return Some(message);
            }
            if let Some(message) = spec_stop(&mut cycle, &todos, &store, spec(), left()) {
                return Some(message);
            }
            let list = todos.list();
            let posture = stop_posture(&list, children_running());
            let blocked = matches!(posture, StopPosture::Ask | StopPosture::Cadence);
            if blocked && says_done(&text) {
                let fingerprint = list.fingerprint();
                if let Some(rung) = cycle.intercept(&fingerprint) {
                    record_intercept(&store, rung, "done_blocked", &fingerprint, cycle.intercepts);
                    let note = DONE_BLOCKED_TEXT.to_owned();
                    return Some(custom(INTERCEPT_CUSTOM_TYPE, note, false));
                }
                record_intercept(&store, cycle.rung, LET_GO, &fingerprint, cycle.intercepts);
            }
            if posture != StopPosture::Continue {
                drop(cycle);
                return inner.as_ref().and_then(|inner| inner(snapshot));
            }
            let fingerprint = list.fingerprint();
            let Some(rung) = cycle.intercept(&fingerprint) else {
                record_intercept(&store, cycle.rung, LET_GO, &fingerprint, cycle.intercepts);
                return None;
            };
            record_intercept(&store, rung, "open", &fingerprint, cycle.intercepts);
            Some(custom(
                INTERCEPT_CUSTOM_TYPE,
                intercept_text(rung, &list),
                rung == 1,
            ))
        })
    };

    TurnCoupling {
        on_prompt,
        on_turn,
        intercept_stop,
    }
}

pub fn install(session: &AgentSession, todos: Arc<TodoStore>, options: Options) {
    session.set_turn_coupling(coupling(session, todos, options));
}
