//! E1: a rewind used to drop the abandoned attempt on the floor. It now leaves
//! a `BranchSummary` behind, written by the summarizer role and replayed by the
//! same projection every other entry goes through.

use crate::scratch;
use scratch::Scratch;
use std::error::Error;
use std::sync::Arc;

use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo};
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, StopReason};

type TestResult = Result<(), Box<dyn Error>>;

struct Seeded {
    session: AgentSession,
    store: yi_session::SharedSession,
    provider: Arc<ProviderStream>,
    _root: Scratch,
}

/// Two turns on one lane; the caller rewinds onto the first assistant reply, so
/// the second turn is the abandoned attempt.
async fn seeded(id: &str) -> Result<Seeded, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-rewind-{id}"))?;
    let mut repo = JsonlRepo::new(root.to_path_buf(), "/tmp/yi-rewind-test");
    let store = repo.create(CreateOptions {
        id: Some(id.to_owned()),
        ..CreateOptions::default()
    })?;
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![
        faux_assistant_message(vec![faux_text("kept reply")], StopReason::Stop),
        faux_assistant_message(
            vec![faux_text("tried the ABANDONED-PATH and it deadlocked")],
            StopReason::Stop,
        ),
    ]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    session.attach_store(Arc::clone(&store))?;
    session.prompt("first ask")?;
    session.wait_idle().await;
    session.prompt("second ask")?;
    session.wait_idle().await;
    Ok(Seeded {
        session,
        store,
        provider,
        _root: root,
    })
}

fn entries(store: &yi_session::SharedSession) -> Vec<Entry> {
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

/// The last entry of the first turn: rewinding here keeps turn one and abandons
/// turn two.
fn first_reply_id(store: &yi_session::SharedSession) -> Option<String> {
    entries(store)
        .into_iter()
        .find(|entry| {
            matches!(
                entry,
                Entry::Message {
                    message: AgentMessage::Assistant { .. },
                    ..
                }
            )
        })
        .map(|entry| entry.id().to_owned())
}

#[tokio::test]
async fn a_rewind_writes_a_branch_summary_the_projection_replays() -> TestResult {
    let seeded = seeded("rewind-one").await?;
    let before = entries(&seeded.store);
    let old_leaf = before.last().ok_or("seed wrote nothing")?.id().to_owned();
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;

    let rewound = yi_runtime::rewind_to(&seeded.session, &target)?;
    let stub = rewound
        .abandoned
        .ok_or("a rewind past a whole turn must hand back the abandoned span")?;
    assert_eq!(stub.from_id, old_leaf, "the stub names the leaf it left");
    assert!(
        stub.messages.iter().any(|message| matches!(
            message,
            AgentMessage::Assistant { .. } | AgentMessage::User { .. }
        )),
        "the abandoned span must carry the orphaned turn's messages"
    );

    seeded.provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text(
            "Tried ABANDONED-PATH; it deadlocked. Do not retry it.",
        )],
        StopReason::Stop,
    )]);
    yi_runtime::summarize_branch(&seeded.session, stub).await;

    let after = entries(&seeded.store);
    let (from_id, summary) = after
        .iter()
        .find_map(|entry| match entry {
            Entry::BranchSummary {
                from_id, summary, ..
            } => Some((from_id.clone(), summary.clone())),
            _ => None,
        })
        .ok_or("the rewind must leave a BranchSummary entry on the lane")?;
    assert_eq!(
        from_id, old_leaf,
        "the entry must name the leaf the branch left, or a reader cannot place it"
    );
    assert!(summary.contains("ABANDONED-PATH"), "{summary}");

    let projected = yi_context::project(&after);
    assert!(
        projected.iter().any(|message| matches!(
            message,
            AgentMessage::BranchSummary { summary, .. } if summary.contains("ABANDONED-PATH")
        )),
        "the same projection every other entry uses must replay it: {projected:?}"
    );
    assert!(
        seeded
            .session
            .messages()
            .iter()
            .any(|message| matches!(message, AgentMessage::BranchSummary { .. })),
        "an idle session must also see it without a reload"
    );

    Ok(())
}

#[tokio::test]
async fn a_failed_summarizer_never_fails_the_rewind() -> TestResult {
    let seeded = seeded("rewind-two").await?;
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;

    let rewound = yi_runtime::rewind_to(&seeded.session, &target)?;
    assert_eq!(
        rewound.leaf.as_deref(),
        Some(target.as_str()),
        "the lane moves whatever the summarizer later does"
    );
    let stub = rewound.abandoned.ok_or("expected an abandoned span")?;

    // Nothing queued: the faux provider errors, which is the failure the entry
    // must not be forged from.
    yi_runtime::summarize_branch(&seeded.session, stub).await;
    assert!(
        !entries(&seeded.store)
            .iter()
            .any(|entry| matches!(entry, Entry::BranchSummary { .. })),
        "a failed summarizer must write no entry rather than an empty one"
    );
    assert_eq!(
        yi_session::lock_session(&seeded.store).leaf_id("main")?,
        Some(target),
        "the rewind itself stands"
    );

    Ok(())
}

#[tokio::test]
async fn an_empty_abandoned_span_writes_nothing() -> TestResult {
    let seeded = seeded("rewind-three").await?;
    let leaf = entries(&seeded.store)
        .last()
        .ok_or("seed wrote nothing")?
        .id()
        .to_owned();

    let rewound = yi_runtime::rewind_to(&seeded.session, &leaf)?;
    assert!(
        rewound.abandoned.is_none(),
        "rewinding onto the leaf abandons nothing, so no summarizer call is earned"
    );
    Ok(())
}

/// Dies with "the new leaf ... is not on the main branch" for a branch the session tree lists.
#[tokio::test]
async fn a_branch_that_was_left_can_be_gone_back_to() -> TestResult {
    let seeded = seeded("rewind-return").await?;
    let old = entries(&seeded.store);
    let old_leaf = old.last().ok_or("seed wrote nothing")?.id().to_owned();
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;
    yi_runtime::rewind_to(&seeded.session, &target)?;
    seeded.provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("Größer gedacht, SECOND-BRANCH")],
        StopReason::Stop,
    )]);
    seeded.session.prompt("ask on the new branch")?;
    seeded.session.wait_idle().await;

    let left = yi_runtime::rewind_to(&seeded.session, &old_leaf)?;
    assert_eq!(left.leaf.as_deref(), Some(old_leaf.as_str()));
    let ids = |entries: &[Entry]| -> Vec<String> {
        entries.iter().map(|entry| entry.id().to_owned()).collect()
    };
    assert_eq!(ids(&entries(&seeded.store)), ids(&old));
    let spoken = format!("{:?}", seeded.session.messages());
    assert!(spoken.contains("ABANDONED-PATH"), "{spoken}");
    assert!(!spoken.contains("SECOND-BRANCH"), "{spoken}");
    let abandoned = left.abandoned.ok_or("the second branch is what was left")?;
    let abandoned = format!("{:?}", abandoned.messages);
    assert!(abandoned.contains("SECOND-BRANCH"), "{abandoned}");
    assert!(
        !abandoned.contains("kept reply"),
        "only what the two do not share: {abandoned}"
    );
    Ok(())
}

/// Dies with the branch summary's spend never booked: a rewind's side call billed the provider
/// and the session's cost total never moved.
#[tokio::test]
async fn a_branch_summary_call_is_booked_in_the_session_cost_total() -> TestResult {
    let seeded = seeded("rewind-cost").await?;
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;
    let stub = yi_runtime::rewind_to(&seeded.session, &target)?
        .abandoned
        .ok_or("expected an abandoned span")?;
    assert_eq!(
        yi_session::lock_session(&seeded.store).stats().cost_total,
        0.0
    );
    seeded
        .provider
        .queue_faux(vec![crate::support::priced_reply(
            "Tried it; deadlocked.",
            0.25,
        )]);
    yi_runtime::summarize_branch(&seeded.session, stub).await;
    let total = yi_session::lock_session(&seeded.store).stats().cost_total;
    assert!((total - 0.25).abs() < 1e-9, "{total}");
    Ok(())
}

/// Dies with the history shrunk under a streaming turn: the unfixed rewind re-attached the
/// store mid-reply and the turn went on writing into messages it no longer owned.
#[tokio::test]
async fn a_rewind_while_a_turn_streams_is_refused_until_it_ends() -> TestResult {
    let seeded = seeded("rewind-running").await?;
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;
    seeded.provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("third reply")],
        StopReason::Stop,
    )]);
    seeded.provider.faux_hold.arm("text_delta", 1);
    seeded.session.prompt("third ask")?;
    for _ in 0..500 {
        if seeded.provider.faux_hold.reached() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(seeded.provider.faux_hold.reached(), "the stream never held");
    let live = seeded.session.messages();
    let lane = yi_session::lock_session(&seeded.store).leaf_id("main")?;

    let refused = yi_runtime::rewind_to(&seeded.session, &target);
    assert_eq!(
        refused.err().as_deref(),
        Some("the current turn is still running")
    );
    assert_eq!(seeded.session.messages(), live, "the live history stands");
    assert_eq!(
        yi_session::lock_session(&seeded.store).leaf_id("main")?,
        lane,
        "the lane did not move"
    );

    assert!(seeded.provider.faux_hold.release());
    seeded.session.wait_idle().await;
    let rewound = yi_runtime::rewind_to(&seeded.session, &target)?;
    assert_eq!(rewound.leaf.as_deref(), Some(target.as_str()));
    Ok(())
}

struct Slow {
    begun: tokio::sync::Notify,
    open: tokio::sync::Notify,
}

impl yi_loop::AgentTool for Slow {
    fn definition(&self) -> yi_types::model::ToolDef {
        yi_types::model::ToolDef {
            name: "slow".to_owned(),
            description: String::new(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
            freeform: None,
        }
    }

    fn execute<'a>(
        &'a self,
        _id: &'a str,
        _args: serde_json::Map<String, serde_json::Value>,
        _signal: &'a yi_loop::interrupt::InterruptSignal,
    ) -> yi_loop::tool::ToolFuture<'a> {
        Box::pin(async move {
            self.begun.notify_one();
            self.open.notified().await;
            let result = yi_types::event::ToolResult {
                content: vec![faux_text("größe: 7")],
                details: serde_json::Value::Null,
                usage: None,
                added_tool_names: None,
                terminate: None,
            };
            yi_loop::ToolOutcome {
                result,
                is_error: false,
            }
        })
    }
}

/// Dies with "No result provided" after a reopen: the summary stood between a call and its result.
#[tokio::test]
async fn a_branch_summary_never_lands_inside_the_turn_sent_after_the_rewind() -> TestResult {
    let seeded = seeded("rewind-midturn").await?;
    let slow = Arc::new(Slow {
        begun: tokio::sync::Notify::new(),
        open: tokio::sync::Notify::new(),
    });
    let tool: Arc<dyn yi_loop::AgentTool> = Arc::clone(&slow) as _;
    seeded.session.set_tools(vec![tool]);
    let session = Arc::new(seeded.session);
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;
    let stub = yi_runtime::rewind_to(&session, &target)?
        .abandoned
        .ok_or("expected an abandoned span")?;
    let call = yi_ai::faux::faux_tool_call("call-1", "slow", serde_json::Map::new());
    seeded.provider.queue_faux(vec![
        faux_assistant_message(vec![faux_text("It deadlocked.")], StopReason::Stop),
        faux_assistant_message(vec![call], StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("sieben")], StopReason::Stop),
    ]);
    seeded.provider.faux_hold.arm("text_delta", 1);
    let summing = Arc::clone(&session);
    let summary = tokio::spawn(async move { yi_runtime::summarize_branch(&summing, stub).await });
    let held = || seeded.provider.faux_hold.reached();
    assert!(crate::support::wait_until(5_000, held).await, "no summary");
    session.prompt("the ask, edited")?;
    slow.begun.notified().await;
    assert!(seeded.provider.faux_hold.release());
    summary.await?;
    slow.open.notify_one();
    session.wait_idle().await;

    let stored = entries(&seeded.store);
    let kinds: Vec<&str> = stored
        .iter()
        .filter_map(|entry| match entry {
            Entry::Message { message, .. } => match message {
                AgentMessage::User { .. } => Some("asked"),
                AgentMessage::Assistant { .. } => Some("said"),
                AgentMessage::ToolResult { .. } => Some("result"),
                _ => None,
            },
            Entry::BranchSummary { .. } => Some("summary"),
            _ => None,
        })
        .collect();
    let turn = ["asked", "said", "asked", "said", "result", "said"];
    assert_eq!(kinds, turn);
    session.attach_store(Arc::clone(&seeded.store))?;
    let messages = session.messages();
    let results = messages
        .iter()
        .filter(|message| matches!(message, AgentMessage::ToolResult { .. }));
    assert_eq!(results.count(), 1, "the reopened session has the result");
    Ok(())
}

/// Dies with a model switch on the branch gone back to taking effect with nothing said.
#[tokio::test]
async fn a_return_from_an_empty_branch_keeps_the_model_in_use() -> TestResult {
    let seeded = seeded("rewind-empty").await?;
    let other = yi_runtime::resolve_model("anthropic", "claude-opus-4-5").ok_or("no model")?;
    seeded.session.set_model(other);
    let left = yi_session::lock_session(&seeded.store).leaf_id("main")?;
    let left = left.ok_or("the switch was not stored")?;
    yi_session::lock_session(&seeded.store).move_lane("main", None)?;
    let mine = faux_model(128_000);
    let config = SessionConfig {
        system_prompt: "sys".to_owned(),
        model: mine.clone(),
        thinking_level: None,
        tool_execution: ExecutionMode::Sequential,
    };
    let session = AgentSession::new(config, Arc::clone(&seeded.provider));
    session.attach_store(Arc::clone(&seeded.store))?;
    yi_runtime::rewind_to(&session, &left)?;
    assert_eq!(session.model().id, mine.id);
    Ok(())
}

/// Dies with that summary lost: the rewind records the model in use again, and the person picks
/// another while it is written, each of which moves the leaf.
#[tokio::test]
async fn a_branch_the_model_was_changed_on_still_leaves_its_summary() -> TestResult {
    let seeded = seeded("rewind-switched").await?;
    let other = yi_runtime::resolve_model("anthropic", "claude-opus-4-5").ok_or("no model")?;
    seeded.session.set_model(other);
    seeded.session.set_model(faux_model(128_000));
    let target = first_reply_id(&seeded.store).ok_or("no assistant entry to rewind onto")?;
    let stub = yi_runtime::rewind_to(&seeded.session, &target)?
        .abandoned
        .ok_or("expected an abandoned span")?;
    let mut other = faux_model(128_000);
    "faux-2".clone_into(&mut other.id);
    seeded.session.set_model(other);
    let summary = faux_assistant_message(vec![faux_text("It deadlocked.")], StopReason::Stop);
    seeded.provider.queue_faux(vec![summary]);
    yi_runtime::summarize_branch(&seeded.session, stub).await;
    let stored = entries(&seeded.store);
    let summed = stored
        .iter()
        .filter(|entry| matches!(entry, Entry::BranchSummary { .. }));
    assert_eq!(summed.count(), 1);
    Ok(())
}
