use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::Arc;

use serde_json::json;
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo};
use yi_types::model::{Effort, Model, ModelCost};

type TestResult = Result<(), Box<dyn Error>>;

fn model(id: &str, reasoning: bool, map: Option<serde_json::Value>) -> Model {
    Model {
        id: id.to_owned(),
        name: id.to_owned(),
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        base_url: "http://localhost:0".to_owned(),
        reasoning,
        input: vec!["text".to_owned()],
        cost: ModelCost::free(),
        context_window: 128_000,
        max_tokens: 16_384,
        compat: None,
        thinking_level_map: map,
        headers: None,
        read_timeout_secs: None,
    }
}

fn session(model: Model, thinking: Option<Effort>, provider: Arc<ProviderStream>) -> AgentSession {
    AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model,
            thinking_level: thinking,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    )
}

/// The level used to live on the shared [`ProviderStream`], so constructing a
/// child rewrote the parent's for the rest of its life.
#[test]
fn a_child_sharing_the_provider_leaves_the_parent_alone() {
    let provider = Arc::new(ProviderStream::new(None));
    let parent = session(
        model("m", true, None),
        Some(Effort::High),
        Arc::clone(&provider),
    );
    let child = session(model("m", true, None), Some(Effort::Low), provider);
    assert_eq!(child.effort(), Effort::Low);
    assert_eq!(parent.effort(), Effort::High);
}

#[test]
fn the_default_is_medium() {
    let provider = Arc::new(ProviderStream::new(None));
    let session = session(model("m", true, None), None, provider);
    assert_eq!(session.effort(), Effort::Medium);
}

#[test]
fn a_non_reasoning_model_clamps_the_default_to_off() {
    let provider = Arc::new(ProviderStream::new(None));
    let session = session(model("m", false, None), None, provider);
    assert_eq!(session.effort(), Effort::Off);
}

#[test]
fn set_effort_returns_what_it_actually_set() {
    let provider = Arc::new(ProviderStream::new(None));
    let session = session(model("m", true, None), None, provider);
    assert_eq!(session.set_effort(Effort::Max), Effort::High);
    assert_eq!(session.effort(), Effort::High);
}

#[test]
fn switching_model_keeps_a_level_the_new_model_advertises() {
    let provider = Arc::new(ProviderStream::new(None));
    let session = session(model("m", true, None), Some(Effort::Low), provider);
    session.set_model(model("n", true, Some(json!({"max": "max"}))));
    assert_eq!(session.effort(), Effort::Low);
}

#[test]
fn switching_model_clamps_a_level_the_new_model_rejects() {
    let provider = Arc::new(ProviderStream::new(None));
    let session = session(
        model("m", true, Some(json!({"max": "max"}))),
        Some(Effort::Max),
        provider,
    );
    session.set_model(model("n", true, None));
    assert_eq!(session.effort(), Effort::High);
}

/// Every effort keystroke calls through `set_model` with the model unchanged;
/// recording that as a change filled the transcript with noise.
#[test]
fn setting_the_same_model_records_nothing() -> TestResult {
    let dir = Scratch::new("yi-effort-noop")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-effort-test");
    let store = repo.create(CreateOptions::default())?;

    let provider = Arc::new(ProviderStream::new(None));
    let session = session(model("m", true, None), None, provider);
    session.attach_store(store.clone())?;
    let before = entry_kinds(&store)?;
    session.set_model(model("m", true, None));
    assert_eq!(entry_kinds(&store)?, before);
    Ok(())
}

/// `main.rs` re-applies an explicit `--model` / `--thinking` after attaching,
/// so a flag outranks what the resumed session recorded. That only works if a
/// set after `attach_store` wins.
#[test]
fn a_set_after_attach_outranks_the_restored_level() -> TestResult {
    let dir = Scratch::new("yi-effort-pin")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-effort-test");
    let store = repo.create(CreateOptions::default())?;
    let id = yi_session::lock_session(&store).metadata().id.clone();

    let provider = Arc::new(ProviderStream::new(None));
    let first = session(model("m", true, None), None, Arc::clone(&provider));
    first.attach_store(store)?;
    first.set_effort(Effort::Low);
    drop(first);

    let second = session(model("m", true, None), Some(Effort::High), provider);
    second.attach_store(repo.open(&id)?)?;
    assert_eq!(second.effort(), Effort::Low, "the store wins on its own");
    second.set_effort(Effort::High);
    assert_eq!(second.effort(), Effort::High);
    Ok(())
}

fn entry_kinds(store: &yi_session::SharedSession) -> Result<Vec<String>, Box<dyn Error>> {
    Ok(yi_session::lock_session(store)
        .find_entries_on_branch(
            "main",
            &yi_session::EntryQuery::default(),
            &yi_session::BranchBounds::default(),
        )?
        .iter()
        .map(|entry| entry.type_name().to_owned())
        .collect())
}

#[test]
fn resume_comes_back_on_the_model_and_effort_it_left_on() -> TestResult {
    let dir = Scratch::new("yi-effort")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-effort-test");
    let store = repo.create(CreateOptions::default())?;
    let id = yi_session::lock_session(&store).metadata().id.clone();

    let provider = Arc::new(ProviderStream::new(None));
    let haiku = yi_runtime::resolve_model("anthropic", "claude-haiku-4-5")
        .ok_or("bundled catalog missing claude-haiku-4-5")?;
    let first = session(model("m", true, None), None, Arc::clone(&provider));
    first.attach_store(store)?;
    first.set_model(haiku);
    first.set_effort(Effort::Low);
    assert_eq!(first.effort(), Effort::Low);
    drop(first);

    let reopened = repo.open(&id)?;
    let second = session(model("m", true, None), None, provider);
    second.attach_store(reopened)?;
    assert_eq!(second.effort(), Effort::Low);
    assert_eq!(second.model().id, "claude-haiku-4-5");
    Ok(())
}

/// Dies with a retry after a failed turn silently going back to the model the user had left: the
/// switch is written on the branch the rewind abandons, and the rewind's re-attach folded only the
/// branch it kept, so the next request went to the old provider while the picker said the new one.
#[tokio::test]
async fn a_rewind_keeps_the_model_and_level_chosen_on_the_branch_it_abandons() -> TestResult {
    rewind_then_resume(true).await
}

/// Dies with the same switch lost on resume when the session opened on its configured model and
/// never recorded it: the kept branch held no model entry, so the re-apply was a no-op and the
/// next process came back on the model the user had left.
#[tokio::test]
async fn a_rewind_records_the_switch_on_a_branch_that_never_named_a_model() -> TestResult {
    rewind_then_resume(false).await
}

async fn rewind_then_resume(record_start: bool) -> TestResult {
    let dir = Scratch::new("yi-rewind-keeps-model")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-effort-test");
    let store = repo.create(CreateOptions::default())?;
    let id = yi_session::lock_session(&store).metadata().id.clone();
    let provider = Arc::new(ProviderStream::new(None).with_forced_faux(true));
    let pick = |provider: &str, id: &str| {
        yi_runtime::resolve_model(provider, id).ok_or(format!("bundled catalog missing {id}"))
    };
    let (before, after) = (
        pick("anthropic", "claude-haiku-4-5")?,
        pick("anthropic", "claude-opus-4-5")?,
    );
    provider.queue_faux(vec![yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text("ok")],
        yi_types::message::StopReason::Stop,
    )]);
    let live = session(model("m", true, None), None, Arc::clone(&provider));
    live.attach_store(store.clone())?;
    if record_start {
        live.set_model(before);
    }
    live.set_effort(Effort::Low);
    live.prompt("first")?;
    live.wait_idle().await;
    live.set_model(after);
    live.set_effort(Effort::High);

    let user = yi_session::lock_session(&store)
        .find_entries_on_branch(
            "main",
            &yi_session::EntryQuery::default(),
            &yi_session::BranchBounds::default(),
        )?
        .iter()
        .find(|entry| {
            matches!(
                entry,
                yi_types::entry::Entry::Message {
                    message: yi_types::message::AgentMessage::User { .. },
                    ..
                }
            )
        })
        .map(|entry| entry.id().to_owned())
        .ok_or("no user entry on the branch")?;
    yi_runtime::rewind_to(&live, &user)?;
    assert_eq!(live.model().id, "claude-opus-4-5");
    assert_eq!(live.effort(), Effort::High);
    drop(live);

    let resumed = session(model("m", true, None), None, provider);
    resumed.attach_store(repo.open(&id)?)?;
    assert_eq!(
        resumed.model().id,
        "claude-opus-4-5",
        "the kept branch records the switch"
    );
    assert_eq!(resumed.effort(), Effort::High);
    Ok(())
}

/// Copies the fixture a build cannot read and resumes it over the faux provider, attaching the
/// store `attaches` times; the Scratch dir lives until the turn has landed.
async fn resumed_over_unread_lines(
    name: &str,
    attaches: usize,
) -> Result<AgentSession, Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let file = dir.join("pi-unknown.jsonl");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/v4-pi-unknown.jsonl");
    std::fs::copy(fixture, &file)?;
    let store = Arc::new(std::sync::Mutex::new(yi_session::load_session(&file)?));
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text("noted")],
        yi_types::message::StopReason::Stop,
    )]);
    let resumed = session(model("m", false, None), None, provider);
    for _ in 0..attaches {
        resumed.attach_store(Arc::clone(&store))?;
    }
    resumed.prompt("carry on")?;
    resumed.wait_idle().await;
    Ok(resumed)
}

fn restore_notes(resumed: &AgentSession) -> Vec<String> {
    (resumed.messages().iter())
        .filter_map(|message| match message {
            yi_types::message::AgentMessage::User {
                content: yi_types::message::UserContent::Text(text),
                attribution:
                    yi_types::message::Attribution::Host(yi_types::message::HostSource::Restore),
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Dies with a resumed session dropping the lines it cannot read without a word: the model is
/// told on its first turn how many lines were kept unread and where the first one is.
#[tokio::test]
async fn a_session_with_unknown_lines_says_so_where_the_user_looks() -> TestResult {
    let resumed = resumed_over_unread_lines("yi-resume-unread", 1).await?;
    let notes = restore_notes(&resumed);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let note = notes.first().ok_or("no restore note")?;
    assert!(
        note.contains("6 lines") && note.contains("line 4"),
        "{note}"
    );
    Ok(())
}

/// Dies with a rewind re-queuing the notice: `rewind_to` attaches the store and `summarize_branch`
/// attaches it again, so a store's unread note must reach the model once however often it attaches.
#[tokio::test]
async fn a_store_attached_twice_queues_the_unread_note_once() -> TestResult {
    let resumed = resumed_over_unread_lines("yi-resume-unread-twice", 2).await?;
    let notes = restore_notes(&resumed);
    assert_eq!(
        notes.len(),
        1,
        "the note was queued once per attach: {notes:?}"
    );
    Ok(())
}
