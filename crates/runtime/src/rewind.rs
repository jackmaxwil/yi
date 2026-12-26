use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, UserContent};
use yi_types::model::LlmContext;

use crate::session::{AgentSession, Status};

/// E1: the summarizer reads an abandoned attempt as material, never as work to
/// continue — the §4.4 framing compaction uses.
const BRANCH_SUMMARY_PROMPT: &str = "The transcript below is an abandoned attempt: the user rewound past it. In at most five sentences, terse and factual, record what was tried, what was learned (findings, errors, dead ends), and any decision that still stands. Do not continue the work and do not give advice.";

/// The entries a rewind orphaned, kept so the branch can be summarized after
/// the lane has already moved.
pub struct BranchStub {
    /// The leaf the lane left.
    pub from_id: String,
    pub leaf: Option<String>,
    pub messages: Vec<AgentMessage>,
}

pub struct Rewound {
    pub leaf: Option<String>,
    /// Handed back for the composer: landing on a user turn means editing it.
    pub unsent: Option<String>,
    /// `None` when the rewind abandoned nothing (landing on the leaf itself).
    pub abandoned: Option<BranchStub>,
}

/// Invariant: a rewind re-attaches the store, replacing the history a running turn is writing, so
/// it is refused until the turn ends. A caller that touches files first asks here before it does.
pub fn ensure_idle(session: &AgentSession) -> Result<(), String> {
    if session.status() == Status::Running {
        return Err("the current turn is still running".to_owned());
    }
    Ok(())
}

/// Selecting a user message rewinds to its *parent*: the point of picking your
/// own message is to stand where you were before you sent it.
pub fn rewind_to(session: &AgentSession, entry_id: &str) -> Result<Rewound, String> {
    ensure_idle(session)?;
    let store = session.store().ok_or("no session store")?;
    let entry = yi_session::lock_session(&store)
        .entry(entry_id)
        .ok_or_else(|| format!("no entry {entry_id}"))?;
    let (leaf, unsent) = match &entry {
        Entry::Message {
            message: AgentMessage::User { content, .. },
            parent_id,
            ..
        } => (parent_id.clone(), Some(user_text(content))),
        Entry::Custom {
            custom_type,
            data,
            parent_id,
            ..
        } => (
            parent_id.clone(),
            custom_text(custom_type, data.as_ref()).into(),
        ),
        other => (Some(other.id().to_owned()), None),
    };
    // Collected before the move: afterwards the branch walk no longer reaches the orphaned span.
    let (mut abandoned, switched) = abandoned_span(&store, leaf.as_deref())?;
    yi_session::lock_session(&store)
        .move_lane("main", leaf.as_deref())
        .map_err(|error| error.to_string())?;
    let (model, effort) = (session.model(), session.effort());
    session
        .attach_store(std::sync::Arc::clone(&store))
        .map_err(|error| error.to_string())?;
    if switched {
        session.restore_choice(model, effort);
    }
    if let Some(stub) = &mut abandoned {
        stub.leaf = yi_session::lock_session(&store)
            .leaf_id("main")
            .map_err(|error| error.to_string())?;
    }
    Ok(Rewound {
        leaf,
        unsent,
        abandoned,
    })
}

fn main_branch(store: &yi_session::SessionStore) -> Result<Vec<Entry>, String> {
    let query = yi_session::EntryQuery {
        order: yi_session::EntryOrder::OldestFirst,
        ..yi_session::EntryQuery::default()
    };
    store
        .find_entries_on_branch("main", &query, &yi_session::BranchBounds::default())
        .map_err(|error| error.to_string())
}

fn abandoned_span(
    store: &yi_session::SharedSession,
    new_leaf: Option<&str>,
) -> Result<(Option<BranchStub>, bool), String> {
    let entries = main_branch(&yi_session::lock_session(store))?;
    let from_id = entries.last().map(|last| last.id().to_owned());
    let mut joined = Vec::new();
    let mut above = new_leaf.map(str::to_owned);
    let start = loop {
        let Some(id) = above else { break 0 };
        if let Some(index) = entries.iter().position(|entry| entry.id() == id) {
            break index.saturating_add(1);
        }
        let entry = yi_session::lock_session(store)
            .entry(&id)
            .filter(|_| !joined.iter().any(|seen: &Entry| seen.id() == id))
            .ok_or_else(|| format!("no entry {id}"))?;
        above = entry.parent_id().map(str::to_owned);
        joined.push(entry);
    };
    let tail = entries
        .get(start..)
        .ok_or("the rewind point is past the main branch")?;
    let switched = tail.iter().chain(&joined).any(|entry| {
        matches!(
            entry,
            Entry::ModelChange { .. } | Entry::ThinkingLevelChange { .. }
        )
    });
    let messages = yi_context::project(tail);
    let stub = from_id.filter(|_| !messages.is_empty());
    let stub = stub.map(|from_id| BranchStub {
        from_id,
        leaf: None,
        messages,
    });
    Ok((stub, switched))
}

/// Best-effort by design: a rewind that already moved the lane must not be
/// undone by a summarizer that failed, so nothing here returns an error.
pub async fn summarize_branch(session: &AgentSession, stub: BranchStub) {
    let model = session
        .compactor()
        .and_then(|compactor| compactor.summarizer.clone())
        .unwrap_or_else(|| session.model());
    let context = LlmContext {
        cache_ttl: yi_types::model::Ttl::Min5,
        cache_tail: true,
        system_prompt: BRANCH_SUMMARY_PROMPT.to_owned(),
        messages: vec![AgentMessage::task(
            &yi_context::serialize_conversation(&stub.messages),
            0,
        )],
        transient: Vec::new(),
        schema: None,
        shared_through: None,
        reuse: yi_types::model::Reuse::OneShot,
        tools: None,
        tool_choice: None,
    };
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let off = model.clamp_effort(yi_types::model::Effort::Off);
    let (reply, usage) =
        crate::compaction::complete_text(session.provider_arc(), &model, &context, off, &signal)
            .await;
    let Some(store) = session.store() else {
        return;
    };
    // A lost cost row must not undo a rewind that already moved the lane.
    crate::spend::book_side_call(&store, "side:branch", usage).ok();
    let Ok(summary) = reply else {
        return;
    };
    let summary = summary.trim().to_owned();
    if summary.is_empty() {
        return;
    }
    // Incident: stored between a running call and its result, a summary lost the result on reopen.
    let running = session.status() == Status::Running;
    let mut main = yi_session::lock_session(&store);
    let mut since = main_branch(&main).unwrap_or_default().into_iter();
    let found = stub
        .leaf
        .is_none_or(|leaf| since.any(|entry| entry.id() == leaf));
    let spoke = since.any(|entry| matches!(entry, Entry::Message { .. }));
    if running
        || !found
        || spoke
        || main
            .append_branch_summary("main", stub.from_id, summary)
            .is_err()
    {
        return;
    }
    drop(main);
    // Mid-turn the in-memory history belongs to the running turn, so the view
    // waits for the next attach; idle, re-projecting is that same attach.
    if session.status() == Status::Idle {
        let _ = session.attach_store(store);
    }
}

pub(crate) fn user_text(content: &UserContent) -> String {
    user_text_joined(content, " ")
}

pub(crate) fn user_text_joined(content: &UserContent, sep: &str) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => yi_types::message::join_text(blocks, sep),
    }
}

fn custom_text(custom_type: &str, data: Option<&serde_json::Value>) -> String {
    data.and_then(|data| data.get("text"))
        .and_then(serde_json::Value::as_str)
        .map_or_else(|| format!("[{custom_type}]"), str::to_owned)
}
