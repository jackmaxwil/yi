use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use yi_tools::{Change, ChangeKind, Checkpoints, TreeId};
use yi_types::checkpoint::{CHECKPOINT_ENTRY_TYPE, CheckpointAt, CheckpointData, TreeSnapshot};
use yi_types::entry::Entry;
use yi_types::message::AgentMessage;

use crate::session::AgentSession;

pub fn checkpoint_root(home: &Path) -> PathBuf {
    home.join(".yi/checkpoints")
}

struct Shadow {
    root: PathBuf,
    cwd: PathBuf,
    opened: std::sync::OnceLock<Option<Checkpoints>>,
}

impl Shadow {
    fn get(&self) -> Option<&Checkpoints> {
        self.opened
            .get_or_init(|| Checkpoints::open(&self.root, &self.cwd).ok())
            .as_ref()
    }
}

impl crate::fetch::CheckpointShow for Shadow {
    fn show(&self, tree: &str, path: &str) -> Result<String, String> {
        let Some(checkpoints) = self.get() else {
            return Err(crate::fetch::CHECKPOINT_MISSING.to_owned());
        };
        crate::fetch::CheckpointShow::show(checkpoints, tree, path)
    }
}

/// Best-effort: without git there is no shadow gitdir and no capture, and nothing else changes.
pub fn wire_turn_checkpoints(
    session: &AgentSession,
    home: &Path,
    cwd: &Path,
) -> Arc<dyn crate::fetch::CheckpointShow> {
    let shadow = Arc::new(Shadow {
        root: checkpoint_root(home),
        cwd: cwd.to_path_buf(),
        opened: std::sync::OnceLock::new(),
    });
    calls()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            cwd.to_path_buf(),
            CallCaptures {
                shadow: Arc::clone(&shadow),
                flight: Flight::Idle,
                noticed: false,
                last: None,
                fault: Fault::None,
            },
        );
    let capture = capture_hook(session, Arc::clone(&shadow), CheckpointAt::TurnStart);
    let broker = session.permission_broker();
    session.set_turn_start_hook(Arc::new(move || {
        if let Some(broker) = &broker {
            broker.begin_turn();
        }
        capture();
    }));
    session.set_turn_end_hook(capture_hook(
        session,
        Arc::clone(&shadow),
        CheckpointAt::TurnEnd,
    ));
    shadow
}

fn capture_hook(
    session: &AgentSession,
    shadow: Arc<Shadow>,
    at: CheckpointAt,
) -> Arc<crate::session::TurnHook> {
    let store = session.store_handle();
    Arc::new(move || {
        let Some(store) = store() else {
            return;
        };
        // Invariant: a call's snapshot still running lands before the turn's end checkpoint.
        if at == CheckpointAt::TurnEnd {
            drop(calls_settled(&shadow.cwd, SNAPSHOT_KILL));
        }
        let span = yi_types::trace::span("checkpoint.capture").arg("at", format!("{at:?}"));
        let captured = shadow.get().map(Checkpoints::capture);
        drop(span);
        if let Some(captured) = &captured {
            note_fault(&shadow.cwd, captured);
        }
        let Some(Ok(tree)) = captured else {
            return;
        };
        let _capture_failure_never_fails_a_turn =
            append_checkpoint(&store, &shadow.cwd, &tree, at.clone(), None);
    })
}

/// A tool never waits on these: one capture runs at a time, and calls during it coalesce into one
/// more. `Off` is where a slow tree stops, since background git must not load a large checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flight {
    Idle,
    Running,
    RunningWithPending,
    Off { last: Duration },
}

struct CallCaptures {
    shadow: Arc<Shadow>,
    flight: Flight,
    noticed: bool,
    /// The tree the newest per-call capture found: what the files were after the last call.
    last: Option<String>,
    fault: Fault,
}

/// Incident: a store whose captures failed said nothing, and undo was missed only when asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fault {
    None,
    Untold(String),
    Told,
}

fn note_fault(cwd: &Path, captured: &Result<TreeId, yi_tools::CheckpointError>) {
    let mut trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(tree) = trees.get_mut(cwd) else {
        return;
    };
    tree.fault = match (captured, &tree.fault) {
        (Ok(_), _) => Fault::None,
        // A capture stopped for its time has a row of its own.
        (Err(yi_tools::CheckpointError::Deadline { .. }), _) | (_, Fault::Told) => return,
        (Err(error), _) => Fault::Untold(error.to_string()),
    };
}

/// Why no checkpoint can be taken, once until one is.
pub(crate) fn take_fault_row(cwd: &Path) -> Option<String> {
    let mut trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let fault = &mut trees.get_mut(cwd)?.fault;
    let Fault::Untold(why) = fault.clone() else {
        return None;
    };
    *fault = Fault::Told;
    Some(format!(
        "[… no checkpoint was taken, so undo cannot bring this turn's files back: {why}]"
    ))
}

/// Whether the project's files differ from what the prompt in hand started on; `None` where
/// no capture can say (no git, or a capture still running past its wait).
pub type TreeProbe = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

const SETTLE_WAIT: Duration = Duration::from_secs(1);

fn settled() -> &'static std::sync::Condvar {
    static SETTLED: std::sync::Condvar = std::sync::Condvar::new();
    &SETTLED
}

type Calls = std::sync::MutexGuard<'static, HashMap<PathBuf, CallCaptures>>;

fn calls_settled(cwd: &Path, wait: Duration) -> Calls {
    let trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let flying = |trees: &mut HashMap<PathBuf, CallCaptures>| {
        (trees.get(cwd))
            .is_some_and(|tree| matches!(tree.flight, Flight::Running | Flight::RunningWithPending))
    };
    let (trees, _) = settled()
        .wait_timeout_while(trees, wait, flying)
        .unwrap_or_else(PoisonError::into_inner);
    trees
}

/// Incident: an over-budget capture left Flight::Off, so the probe answered nothing.
fn settled_tree(cwd: &Path) -> Option<String> {
    let trees = calls_settled(cwd, SETTLE_WAIT);
    let tree = trees.get(cwd)?;
    matches!(tree.flight, Flight::Idle | Flight::Off { .. })
        .then(|| tree.last.clone())
        .flatten()
}

fn turn_start(entry: &Entry) -> Option<CheckpointData> {
    match entry {
        Entry::Custom {
            custom_type,
            data: Some(data),
            ..
        } if custom_type == CHECKPOINT_ENTRY_TYPE => {
            serde_json::from_value::<CheckpointData>(data.clone())
                .ok()
                .filter(|start| start.at == CheckpointAt::TurnStart)
        }
        _ => None,
    }
}

fn turn_start_tree(store: &yi_session::SharedSession) -> Option<String> {
    let session = yi_session::lock_session(store);
    let entries: Vec<&Entry> = session.entries().collect();
    entries
        .into_iter()
        .rev()
        .find_map(|entry| turn_start(entry).map(|start| start.tree))
}

/// Incident: a turn of 22 read-only commands was told "3 changes have landed" and "Work landed",
/// because a command the classifier cannot prove read-only was counted as a change.
pub fn tree_probe(session: &AgentSession, cwd: &Path) -> TreeProbe {
    let (store, cwd) = (session.store_handle(), cwd.to_path_buf());
    Arc::new(move || Some(settled_tree(&cwd)? != turn_start_tree(&store()?)?))
}

pub(crate) const SNAPSHOT_BUDGET: Duration = Duration::from_millis(500);
const SNAPSHOT_KILL: Duration = Duration::from_secs(5);

fn calls() -> &'static Mutex<HashMap<PathBuf, CallCaptures>> {
    static CALLS: OnceLock<Mutex<HashMap<PathBuf, CallCaptures>>> = OnceLock::new();
    CALLS.get_or_init(Mutex::default)
}

/// Past its budget a capture turns the tree's per-call snapshots off; at it, they stay on.
#[must_use]
pub fn over_budget(elapsed: Duration, budget: Duration) -> bool {
    elapsed > budget
}

/// After a mutating call. A refused thread leaves the capture to the turn's own.
pub(crate) fn note_mutating_call(cwd: &Path, call: &str, store: yi_session::SharedSession) {
    let mut trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(tree) = trees.get_mut(cwd) else {
        return;
    };
    match tree.flight {
        Flight::Off { .. } => return,
        Flight::Running | Flight::RunningWithPending => {
            tree.flight = Flight::RunningWithPending;
            return;
        }
        Flight::Idle => tree.flight = Flight::Running,
    }
    let (shadow, cwd_owned, call) = (Arc::clone(&tree.shadow), cwd.to_path_buf(), call.to_owned());
    let spawned = std::thread::Builder::new()
        .name("yi-call-capture".to_owned())
        .spawn(move || capture_calls(&shadow, &cwd_owned, call, &store));
    if spawned.is_err() {
        tree.flight = Flight::Idle;
    }
}

/// A coalesced capture answers several calls, so it names none.
fn capture_calls(shadow: &Shadow, cwd: &Path, first: String, store: &yi_session::SharedSession) {
    let mut call = Some(first);
    loop {
        let begun = Instant::now();
        let captured = shadow
            .get()
            .map(|checkpoints| checkpoints.own_index().capture_within(SNAPSHOT_KILL));
        let elapsed = begun.elapsed();
        if let Some(captured) = &captured {
            note_fault(cwd, captured);
        }
        if let Some(Ok(tree)) = &captured {
            let data = TreeSnapshot {
                tree: tree.as_str().to_owned(),
                call: call.take(),
                root: Some(cwd.to_string_lossy().into_owned()),
            };
            let _a_failed_append_never_fails_a_turn =
                yi_session::lock_session(store).append_custom_record(&data);
        }
        let killed = matches!(
            captured,
            Some(Err(yi_tools::CheckpointError::Deadline { .. }))
        );
        let mut trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
        let Some(tree) = trees.get_mut(cwd) else {
            return;
        };
        if let Some(Ok(found)) = &captured {
            tree.last = Some(found.as_str().to_owned());
        }
        if killed || over_budget(elapsed, SNAPSHOT_BUDGET) {
            tree.flight = Flight::Off { last: elapsed };
            tree.noticed = false;
            settled().notify_all();
            return;
        }
        match tree.flight {
            Flight::RunningWithPending => tree.flight = Flight::Running,
            Flight::Idle | Flight::Running | Flight::Off { .. } => {
                tree.flight = Flight::Idle;
                settled().notify_all();
                return;
            }
        }
    }
}

/// The milliseconds of the capture that turned `cwd`'s per-call snapshots off, if they are.
fn steps_off(cwd: &Path) -> Option<u64> {
    let trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let Flight::Off { last } = trees.get(cwd)?.flight else {
        return None;
    };
    u64::try_from(last.as_millis()).ok()
}

/// The notice a surface shows at the cut: the capture that turned snapshots off, and its budget.
#[must_use]
pub fn snapshots_off_row(cwd: &Path) -> Option<String> {
    let trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let Flight::Off { last } = trees.get(cwd)?.flight else {
        return None;
    };
    Some(row(last))
}

/// [`snapshots_off_row`] that spends its cut: the first model-facing result after it carries the
/// row, and the calls behind it do not.
#[must_use]
pub fn take_snapshots_off_row(cwd: &Path) -> Option<String> {
    let mut trees = calls().lock().unwrap_or_else(PoisonError::into_inner);
    let tree = trees.get_mut(cwd)?;
    let Flight::Off { last } = tree.flight else {
        return None;
    };
    if std::mem::replace(&mut tree.noticed, true) {
        return None;
    }
    Some(row(last))
}

fn row(last: Duration) -> String {
    format!(
        "[… per-call snapshots off: last capture {:.1} s (snapshot.budget_ms {}); t.head() still works]",
        last.as_secs_f64(),
        SNAPSHOT_BUDGET.as_millis()
    )
}

/// Invariant: the anchor is read inside the one lock the append takes. A second `lock_session`
/// here would deadlock, since the turn hook that calls this already runs under the store's lock.
fn append_checkpoint(
    store: &yi_session::SharedSession,
    root: &Path,
    tree: &TreeId,
    at: CheckpointAt,
    after: Option<&TreeId>,
) -> Result<(), String> {
    let steps_off = (at == CheckpointAt::TurnEnd).then(|| steps_off(root));
    let mut session = yi_session::lock_session(store);
    let leaf = session.leaf_id("main").ok().flatten();
    let data = CheckpointData {
        tree: tree.as_str().to_owned(),
        at,
        after: after.map(|tree| tree.as_str().to_owned()),
        leaf,
        root: Some(root.to_string_lossy().into_owned()),
        steps_off: steps_off.flatten(),
    };
    session
        .append_custom_record(&data)
        .map(|_id| ())
        .map_err(|error| error.to_string())
}

/// What a rewind moves, spelled the way the picker spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Conversation,
    Files,
    Both,
}

/// One turn as a picker reads it: the capture that opened it, the end that closes it, and the
/// user message it opened on. `end: None` is an open turn: listed, never previewed.
pub struct Turn {
    pub index: usize,
    pub start: CheckpointData,
    pub end: Option<CheckpointData>,
    pub leaf: Option<String>,
    pub prompt: Option<String>,
    pub timestamp: u64,
    pub entry_id: String,
}

/// The `main` lane's turns, oldest first and 1-based: each `TurnStart` paired with the nearest
/// `TurnEnd` recorded before the next start. An `Undo` record is not a turn; it is a redo.
#[must_use]
pub fn turns(store: &yi_session::SharedSession) -> Vec<Turn> {
    let entries = branch_entries(store);
    let mut turns: Vec<Turn> = Vec::new();
    let mut open: Option<Turn> = None;
    for (at, entry) in entries.iter().enumerate() {
        let Entry::Custom {
            id,
            custom_type,
            data: Some(data),
            timestamp,
            ..
        } = entry
        else {
            continue;
        };
        if custom_type != CHECKPOINT_ENTRY_TYPE {
            continue;
        }
        let Ok(data) = serde_json::from_value::<CheckpointData>(data.clone()) else {
            continue;
        };
        match data.at {
            CheckpointAt::TurnStart => {
                if let Some(previous) = open.take() {
                    turns.push(previous);
                }
                let (entry_id, prompt) = opened_on(&entries, at, id);
                open = Some(Turn {
                    index: 0,
                    leaf: data.leaf.clone(),
                    start: data,
                    end: None,
                    prompt,
                    timestamp: *timestamp,
                    entry_id,
                });
            }
            CheckpointAt::TurnEnd => {
                if let Some(previous) = open.take() {
                    turns.push(Turn {
                        end: Some(data),
                        ..previous
                    });
                }
            }
            CheckpointAt::Undo | CheckpointAt::Other(_) => {}
        }
    }
    if let Some(open) = open {
        turns.push(open);
    }
    for (n, turn) in turns.iter_mut().enumerate() {
        turn.index = n.saturating_add(1);
        if turn.leaf.is_none() {
            turn.leaf = turn.end.as_ref().and_then(|end| end.leaf.clone());
        }
    }
    turns
}

pub fn undo(store: &yi_session::SharedSession, project: &Path, home: &Path) -> UndoOutcome {
    let Some((data, since)) = undo_target(store) else {
        return UndoOutcome::NoCheckpoint;
    };
    restore_tree(store, project, home, &data, since, Scope::Both, || Ok(()))
}

/// Invariant: the replaced tree is recorded after `rewind` moves the lane, on the branch it lands
/// on; recorded before it, the record is off-branch and the next undo reverts the turn before.
pub fn undo_to(
    store: &yi_session::SharedSession,
    entry_id: &str,
    project: &Path,
    home: &Path,
    rewind: impl FnOnce() -> Result<(), String>,
) -> UndoOutcome {
    restore_scoped(store, entry_id, project, home, Scope::Both, rewind)
}

/// The one restore path every surface calls: the entry names the turn, the scope names what moves.
pub fn restore_scoped(
    store: &yi_session::SharedSession,
    entry_id: &str,
    project: &Path,
    home: &Path,
    scope: Scope,
    rewind: impl FnOnce() -> Result<(), String>,
) -> UndoOutcome {
    match scope {
        Scope::Conversation => conversation_only(rewind),
        Scope::Files | Scope::Both => match target(store, entry_id) {
            Some((data, since)) => restore_tree(store, project, home, &data, since, scope, rewind),
            None => UndoOutcome::NoCheckpoint,
        },
    }
}

/// Files only, the conversation left where it is: the deliberate exception to the turn's pair,
/// recorded as an `Undo` with `after` so the next undo reverses exactly what this one moved.
pub fn restore_files(
    store: &yi_session::SharedSession,
    entry_id: &str,
    project: &Path,
    home: &Path,
) -> UndoOutcome {
    restore_scoped(store, entry_id, project, home, Scope::Files, || Ok(()))
}

/// The change list the restore behind `entry_id` would apply, with nothing written: a picker's
/// preview, so it can never name a path the act leaves alone. An open turn is refused.
pub fn preview(
    store: &yi_session::SharedSession,
    project: &Path,
    home: &Path,
    entry_id: &str,
) -> Result<Vec<Change>, String> {
    let Some(turn) = turns(store)
        .into_iter()
        .find(|turn| turn.entry_id == entry_id)
    else {
        return Err(NO_TURN.to_owned());
    };
    let (Some(_end), Some(since)) = (turn.end, newest_end(store)) else {
        return Err(NO_END.to_owned());
    };
    let tree = TreeId::new(turn.start.tree);
    let checkpoints = Checkpoints::open_holding(&checkpoint_root(home), project, &tree)
        .map_err(|error| error.to_string())?;
    let since = TreeId::new(since);
    if !checkpoints.holds(&since) {
        return Err(END_ELSEWHERE.to_owned());
    }
    checkpoints
        .plan(&tree, Some(&since))
        .map_err(|error| error.to_string())
}

/// The tree a restore pairs with: the session's newest turn end, or what an `Undo` replaced.
/// Incident: a conversation-only rewind leaves later turns' files on disk; the newest wins.
fn newest_end(store: &yi_session::SharedSession) -> Option<String> {
    let session = yi_session::lock_session(store)
        .find_entries(&checkpoint_query())
        .unwrap_or_default();
    parse(session)
        .into_iter()
        .find_map(|recorded| match recorded.data.at {
            CheckpointAt::TurnEnd => Some(recorded.data.tree),
            CheckpointAt::Undo => recorded.data.after,
            CheckpointAt::TurnStart | CheckpointAt::Other(_) => None,
        })
}

/// The turn start a chosen entry belongs to, and the tree to pair it with: the walk the act uses,
/// so a preview and the restore behind it resolve the same pair.
fn target(
    store: &yi_session::SharedSession,
    entry_id: &str,
) -> Option<(CheckpointData, Option<String>)> {
    let entries = branch_entries(store);
    let at = entries.iter().position(|entry| entry.id() == entry_id)?;
    let after = entries.get(at..).unwrap_or_default().iter();
    let before = entries.get(..at).unwrap_or_default().iter().rev();
    let found = after
        .take_while(|entry| !is_tool_result(entry))
        .find_map(turn_start);
    let start = found.or_else(|| {
        before
            .take_while(|entry| !is_tool_result(entry))
            .find_map(turn_start)
    })?;
    Some((start, newest_end(store)))
}

/// The user message a turn opened on, and its text. The start capture runs beside the first
/// request, so it lands on either side of the prompt; a tool result ends the search on both sides.
fn opened_on(entries: &[Entry], at: usize, own: &str) -> (String, Option<String>) {
    let user = |entry: &Entry| match entry {
        Entry::Message {
            id,
            message: AgentMessage::User { content, .. },
            ..
        } => Some((id.clone(), Some(crate::rewind::user_text(content)))),
        _ => None,
    };
    let after = entries
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|entry| !is_tool_result(entry));
    let before = entries
        .get(..at)
        .unwrap_or_default()
        .iter()
        .rev()
        .take_while(|entry| !is_tool_result(entry));
    after
        .chain(before)
        .find_map(user)
        .unwrap_or_else(|| (own.to_owned(), None))
}

fn is_tool_result(entry: &Entry) -> bool {
    matches!(
        entry,
        Entry::Message {
            message: AgentMessage::ToolResult { .. },
            ..
        }
    )
}

fn branch_entries(store: &yi_session::SharedSession) -> Vec<Entry> {
    yi_session::lock_session(store)
        .find_entries_on_branch(
            "main",
            &yi_session::EntryQuery {
                order: yi_session::EntryOrder::OldestFirst,
                ..yi_session::EntryQuery::default()
            },
            &yi_session::BranchBounds::default(),
        )
        .unwrap_or_default()
}

fn conversation_only(rewind: impl FnOnce() -> Result<(), String>) -> UndoOutcome {
    match rewind() {
        Ok(()) => UndoOutcome::Restored {
            changes: Vec::new(),
            scoped: false,
            scope: Scope::Conversation,
        },
        Err(error) => UndoOutcome::Failed(format!("the conversation did not rewind: {error}")),
    }
}

fn restore_tree(
    store: &yi_session::SharedSession,
    project: &Path,
    home: &Path,
    data: &CheckpointData,
    since: Option<String>,
    scope: Scope,
    rewind: impl FnOnce() -> Result<(), String>,
) -> UndoOutcome {
    let tree = TreeId::new(data.tree.clone());
    let checkpoints = match Checkpoints::open_holding(&checkpoint_root(home), project, &tree) {
        Ok(checkpoints) => checkpoints,
        Err(error) => return UndoOutcome::Failed(error.to_string()),
    };
    let since = since.map(TreeId::new);
    // A session across the one-store upgrade: its start in one store, its newest end in the other.
    // Nothing moves, since what the turn moved cannot be told from what the user changed after it.
    if since
        .as_ref()
        .is_some_and(|since| !checkpoints.holds(since))
    {
        return UndoOutcome::Failed(END_ELSEWHERE.to_owned());
    }
    let replaced = match checkpoints.capture() {
        Ok(tree) => tree,
        Err(error) => return UndoOutcome::Failed(error.to_string()),
    };
    let restored = match checkpoints.restore(&tree, since.as_ref()) {
        Ok(changes) => changes,
        Err(error) => return UndoOutcome::Failed(error.to_string()),
    };
    let after = match checkpoints.capture() {
        Ok(tree) => tree,
        Err(error) => return UndoOutcome::Failed(error.to_string()),
    };
    let rewound = match scope {
        // The deliberate exception: a files-only restore leaves the conversation where it is.
        Scope::Files => Ok(()),
        // Not reached: a conversation-only rewind is answered before any checkpoint is read, and
        // the arm keeps the match exhaustive without a wildcard.
        Scope::Both | Scope::Conversation => rewind(),
    };
    if let Err(error) =
        append_checkpoint(store, project, &replaced, CheckpointAt::Undo, Some(&after))
    {
        return UndoOutcome::Failed(error);
    }
    if let Err(error) = rewound {
        return UndoOutcome::Failed(format!(
            "{}, but the conversation did not rewind: {error}",
            describe_undo(&restored, since.is_some())
        ));
    }
    UndoOutcome::Restored {
        changes: restored,
        scoped: since.is_some(),
        scope,
    }
}

const NO_TURN: &str = "no checkpoint holds the files from before that message";
const NO_END: &str =
    "this turn's end is not in the checkpoint store; nothing was restored, so nothing moved";
const END_ELSEWHERE: &str = "this turn's end is not in the checkpoint store (a session from before the upgrade has it in an older checkpoint store, or git could not read it); nothing was restored, so nothing moved";

pub enum UndoOutcome {
    Restored {
        changes: Vec<Change>,
        scoped: bool,
        scope: Scope,
    },
    NoCheckpoint,
    Failed(String),
}

impl UndoOutcome {
    /// Whether the restore paired with a turn end: without one, every changed path moved.
    #[must_use]
    pub fn scoped(&self) -> bool {
        matches!(self, UndoOutcome::Restored { scoped: true, .. })
    }
}

/// Every surface names each kept path: a file the restore skipped is invisible otherwise.
pub fn undo_notes(changes: &[Change], scoped: bool) -> Vec<String> {
    let kept = paths(changes, |kind| kind == ChangeKind::Kept);
    let mut notes = Vec::new();
    if !kept.is_empty() {
        notes.push(format!(
            "[kept {} of {} — changed since the turn ended, left as you have it: {}]",
            kept.len(),
            changes.len(),
            kept.join(", ")
        ));
    }
    if !scoped {
        notes.push(
            "[unscoped — no turn-end checkpoint pairs with this one, so every path changed \
             since it moved]"
                .to_owned(),
        );
    }
    notes
}

pub fn describe_undo(changes: &[Change], scoped: bool) -> String {
    let moved = paths(changes, |kind| kind != ChangeKind::Kept);
    let mut parts = vec![match moved.len() {
        0 => "nothing to restore — no file changed since the checkpoint".to_owned(),
        1 => format!("restored 1 file — {}", moved.join(", ")),
        n => format!("restored {n} files — {}", moved.join(", ")),
    }];
    parts.extend(undo_notes(changes, scoped));
    parts.join("; ")
}

fn paths(changes: &[Change], wanted: impl Fn(ChangeKind) -> bool) -> Vec<String> {
    let mut names: Vec<String> = changes
        .iter()
        .filter(|change| wanted(change.kind))
        .map(|change| change.path.display().to_string())
        .collect();
    names.sort();
    names.dedup();
    names
}

pub struct RecordedCheckpoint {
    pub data: CheckpointData,
    pub timestamp: u64,
}

fn checkpoint_query() -> yi_session::EntryQuery {
    yi_session::EntryQuery {
        custom_type: Some(CHECKPOINT_ENTRY_TYPE.to_owned()),
        order: yi_session::EntryOrder::NewestFirst,
        ..yi_session::EntryQuery::default()
    }
}

pub fn recorded(store: &yi_session::SharedSession) -> Vec<RecordedCheckpoint> {
    let entries = yi_session::lock_session(store)
        .find_entries_on_branch(
            "main",
            &checkpoint_query(),
            &yi_session::BranchBounds::default(),
        )
        .unwrap_or_default();
    parse(entries)
}

fn parse(entries: Vec<Entry>) -> Vec<RecordedCheckpoint> {
    entries
        .into_iter()
        .filter_map(|entry| {
            let Entry::Custom {
                data, timestamp, ..
            } = entry
            else {
                return None;
            };
            serde_json::from_value(data?)
                .ok()
                .map(|data| RecordedCheckpoint { data, timestamp })
        })
        .collect()
}

/// Walks to the turn's start, or to what an undo replaced (so the second is a redo), paired
/// with the newest turn end after it: a follow-up's start can land before this turn's end.
fn undo_target(store: &yi_session::SharedSession) -> Option<(CheckpointData, Option<String>)> {
    let recorded = recorded(store);
    let index = recorded.iter().position(|recorded| {
        matches!(
            recorded.data.at,
            CheckpointAt::TurnStart | CheckpointAt::Undo
        )
    })?;
    let target = recorded.get(index)?.data.clone();
    let since = match target.at {
        CheckpointAt::Undo => target.after.clone(),
        _ => recorded
            .iter()
            .take(index)
            .find(|recorded| recorded.data.at == CheckpointAt::TurnEnd)
            .map(|recorded| recorded.data.tree.clone()),
    };
    Some((target, since))
}
