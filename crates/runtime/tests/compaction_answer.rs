use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_context::{Settings, Tokens};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig, SubagentHost};
use yi_types::event::{AgentEvent, Wait};
use yi_types::message::{AgentMessage, StopReason, join_text};

use crate::faux_model::faux_model;
use crate::scratch::Scratch;

type Fallible = Result<(), Box<dyn Error>>;

const WINDOW: u64 = 200_000;
/// 45% and 80% of [`WINDOW`]; the record a run appends after its reply counts for a few more.
const ANSWERED: i64 = 90_000;
const WORKING: i64 = 160_000;

const SUMMARY: &str = "## Goal\nCarry the work on";

fn used(content: Vec<yi_types::message::Content>, stop: StopReason, total: i64) -> AgentMessage {
    let mut message = faux_assistant_message(content, stop);
    if let AgentMessage::Assistant { usage, .. } = &mut message {
        usage.input = total;
        usage.total_tokens = total;
    }
    message
}

fn say(text: &str, total: i64) -> AgentMessage {
    used(vec![faux_text(text)], StopReason::Stop, total)
}

/// A reply that outgrows the kept tail, so a compaction after it has something to cut.
fn long() -> AgentMessage {
    say(&"earlier work, step by step. ".repeat(400), 3_000)
}

struct Rig {
    session: AgentSession,
    provider: Arc<ProviderStream>,
    host: Arc<SubagentHost>,
    root: Scratch,
}

/// A root wired as `yi` wires one, whose first turn is already answered.
async fn rig(exits_idle: bool) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new("yi-compact-answer")?;
    let provider = Arc::new(ProviderStream::new(None));
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(WINDOW),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    session.enable_compaction_with(Settings {
        keep_recent_tokens: Tokens(1_000),
        ..Settings::default()
    });
    let wiring = yi_runtime::RuntimeWiring {
        exits_idle,
        ..crate::wiring::root_wiring(Arc::clone(&provider), &root)
    };
    let host = yi_runtime::attach_runtime(&mut session, wiring);
    session.attach_store(crate::support::memory_store("compact-answer"))?;
    let rig = Rig {
        session,
        provider,
        host,
        root,
    };
    rig.ask("start", vec![long()]).await?;
    Ok(rig)
}

impl Rig {
    async fn ask(&self, text: &str, script: Vec<AgentMessage>) -> Fallible {
        self.provider.queue_faux(script);
        self.session.prompt(text)?;
        self.rest().await
    }

    /// Past the answer, its end hook and any compaction it opened: the last starts within a tick
    /// of the settle, so a session still idle a moment later has opened none.
    async fn rest(&self) -> Fallible {
        let settled = async {
            self.session.wait_idle().await;
            self.session.wait_settled().await;
            tokio::time::sleep(Duration::from_millis(150)).await;
            self.session.wait_idle().await;
        };
        Ok(tokio::time::timeout(Duration::from_secs(20), settled).await?)
    }

    fn compacted(&self) -> bool {
        matches!(
            self.session.messages().first(),
            Some(AgentMessage::CompactionSummary { .. })
        )
    }

    /// The newest reply in view.
    fn last(&self) -> String {
        (self.session.messages().iter().rev())
            .find_map(|message| match message {
                AgentMessage::Assistant { content, .. } => Some(join_text(content, "")),
                _ => None,
            })
            .unwrap_or_default()
    }
}

/// Dies with an answer past 45% left for the next message to pay for, or one under 45% compacted.
#[tokio::test]
async fn an_answer_past_the_limit_is_followed_by_a_compaction() -> Fallible {
    let under = rig(false).await?;
    let script = vec![say("done", ANSWERED - 1_000), say(SUMMARY, 500)];
    under.ask("go on", script).await?;
    assert!(!under.compacted(), "compacted under the limit");

    let past = rig(false).await?;
    let script = vec![say("done", ANSWERED + 1), say(SUMMARY, 500)];
    past.ask("go on", script).await?;
    assert!(past.compacted(), "left as it was");
    assert_eq!(past.last(), "done", "the answer stays in view");
    Ok(())
}

/// Dies with auto-compaction switched off by its own success: three ordinary answers in a row,
/// each past the limit, read as a window that refills by itself.
#[tokio::test]
async fn answers_that_each_compact_never_pause_the_next() -> Fallible {
    let rig = rig(false).await?;
    let full = "a long finding, na\u{ef}ve and all. ".repeat(2_500);
    for turn in 1..=5 {
        let script = vec![say(&full, ANSWERED + 1), say(SUMMARY, 500)];
        rig.ask("go on", script).await?;
        let store = rig.session.store().ok_or("no store")?;
        let query = yi_session::EntryQuery::default();
        let entries = yi_session::lock_session(&store).find_entries(&query)?;
        let compactions = (entries.iter())
            .filter(|entry| matches!(entry, yi_types::entry::Entry::Compaction { .. }))
            .count();
        assert_eq!(compactions, turn, "answer {turn} left as it was");
    }
    Ok(())
}

/// Dies with a message typed while the answer's compaction runs lost, refused or run before it.
#[tokio::test]
async fn a_message_sent_during_it_waits_and_then_runs() -> Fallible {
    let rig = rig(false).await?;
    let quick = Duration::ZERO;
    rig.provider.queue_faux_timed(vec![
        (say("done", ANSWERED + 1), quick),
        (say(SUMMARY, 500), Duration::from_millis(700)),
        (say("second answer", 600), quick),
    ]);
    let mut events = rig.session.subscribe();
    rig.session.prompt("go on")?;
    let started = async {
        while let Ok(event) = events.recv().await {
            if matches!(
                event,
                AgentEvent::Wait {
                    wait: Some(Wait::Compaction { .. })
                }
            ) {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), started).await?;
    assert!(!rig.compacted(), "the compaction ended before the message");
    let message = yi_runtime::session::user_input("and now this");
    assert!(rig.session.submit_message(message)?.is_some(), "not queued");
    rig.rest().await?;
    assert!(rig.compacted(), "the message cut the compaction off");
    assert_eq!(rig.last(), "second answer");
    Ok(())
}

fn call(id: &str, tool: &str, args: Value) -> Result<AgentMessage, Box<dyn Error>> {
    let args = args.as_object().cloned().ok_or("arguments")?;
    let call = faux_tool_call(id, tool, args);
    Ok(used(vec![call], StopReason::ToolUse, 4_000))
}

/// An answer past the limit, and the summary a compaction that must not run would take: without
/// one it fails, and a session left whole by a failure looks like one left alone.
fn so_far() -> Vec<AgentMessage> {
    vec![say("so far", ANSWERED + 1), say(SUMMARY, 500)]
}

/// Dies with a compaction paid for by a run that exits with its answer, or spent on a turn that
/// failed, whose next prompt is most likely the same work again.
#[tokio::test]
async fn a_run_that_exits_or_failed_is_left_alone() -> Fallible {
    let one_shot = rig(true).await?;
    one_shot.ask("go on", so_far()).await?;
    assert!(!one_shot.compacted(), "a run that exits with its answer");

    let failed = rig(false).await?;
    let mut look = call("l", "bash", json!({"command": "true"}))?;
    if let AgentMessage::Assistant { usage, .. } = &mut look {
        usage.total_tokens = ANSWERED + 1;
        usage.input = ANSWERED + 1;
    }
    let error = used(vec![faux_text("no")], StopReason::Error, 0);
    let script = vec![look, error, say(SUMMARY, 500)];
    failed.ask("go on", script).await?;
    assert!(!failed.compacted(), "a turn that failed");
    Ok(())
}

/// Dies with a compaction that cuts what the session still works from while its command runs.
#[tokio::test]
async fn an_answer_beside_a_running_command_is_left_alone() -> Fallible {
    let rig = rig(false).await?;
    let sleep = json!({"command": "sleep 20", "wait": 1});
    rig.provider.queue_faux(vec![call("j", "bash", sleep)?]);
    rig.ask("go on", so_far()).await?;
    assert_eq!(rig.last(), "so far");
    assert!(!rig.compacted(), "a command still running");
    rig.session.retire();
    Ok(())
}

/// As above, for a wait still open when the user asks for the state of things: its wake
/// continues the work.
#[tokio::test]
async fn an_answer_beside_an_open_wait_is_left_alone() -> Fallible {
    let rig = rig(false).await?;
    let hour = json!({"on": "clock://in 1h"});
    rig.ask("go on", vec![call("w", "wait", hour)?]).await?;
    rig.ask("how is it going?", so_far()).await?;
    assert_eq!(rig.last(), "so far");
    assert!(!rig.compacted(), "a wait not yet met");
    Ok(())
}

/// As above, for a child whose report the session is owed.
#[tokio::test]
async fn an_answer_beside_a_running_child_is_left_alone() -> Fallible {
    let rig = rig(false).await?;
    let slow = Duration::from_secs(20);
    (rig.provider).queue_faux_timed(vec![(say("child", 600), slow)]);
    (rig.host).spawn("look around".to_owned(), Map::new())?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    rig.ask("go on", so_far()).await?;
    assert_eq!(rig.last(), "so far");
    assert!(!rig.compacted(), "a child still running");
    Ok(())
}

/// Dies with a failed summary that loses the history, is retried in the middle of the next turn,
/// or is retried after every answer for good.
#[tokio::test]
async fn a_failed_one_keeps_the_history_and_stops_after_three() -> Fallible {
    let rig = rig(false).await?;
    let blank = || say("", 0);
    for turn in 0..3 {
        let answer = say(&format!("answer {turn}"), ANSWERED + 1);
        rig.ask("go on", vec![answer, blank(), blank()]).await?;
        assert!(!rig.compacted(), "turn {turn}");
        assert_eq!(rig.last(), format!("answer {turn}"));
    }
    let script = vec![say("answer 3", ANSWERED + 1), say(SUMMARY, 500)];
    rig.ask("go on", script).await?;
    assert!(!rig.compacted(), "a fourth try after three failures");
    Ok(())
}

/// Dies with unfinished work cut before 80% of the window, or never cut there.
#[tokio::test]
async fn work_still_going_compacts_only_past_eighty_percent() -> Fallible {
    let look = |rig: &Rig, total| -> Result<AgentMessage, Box<dyn Error>> {
        let path = rig.root.join("note.txt");
        std::fs::write(&path, "na\u{ef}ve\n")?;
        let args = json!({"path": path}).as_object().cloned();
        let read = faux_tool_call("r", "read", args.ok_or("arguments")?);
        Ok(used(vec![read], StopReason::ToolUse, total))
    };
    let under = rig(false).await?;
    let read = look(&under, WORKING - 1_000)?;
    let script = vec![read, say("done", 600), say(SUMMARY, 500)];
    under.ask("go on", script).await?;
    assert_eq!(under.last(), "done");
    assert!(!under.compacted(), "compacted under the limit");

    let past = rig(false).await?;
    let read = look(&past, WORKING + 1)?;
    let script = vec![read, say(SUMMARY, 500), say("done", 600)];
    past.ask("go on", script).await?;
    assert!(past.compacted(), "left as it was");
    assert_eq!(past.last(), "done");
    Ok(())
}
