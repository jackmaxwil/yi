//! The worker's own builders against the frames the binary printed before they were typed: the
//! fixtures are crates/types/tests/fixtures/acp, recorded and rebuilt as that test says.
use std::error::Error;

use serde_json::Value;
use yi_acp::update::{self as build, IdMap, ReplayFrame, to_updates, update_notification};
use yi_types::acp_update::{AcpCustomUpdate, AcpPermissionClosed, AcpYiUpdate as U};
use yi_types::event::{AgentEvent, ToolResult};
use yi_types::message::{Content, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn fixture_lines() -> Result<Vec<String>, Box<dyn Error>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/acp");
    let mut lines = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && !path.ends_with("permission-closed-v1.jsonl") {
            lines.extend(std::fs::read_to_string(path)?.lines().map(str::to_owned));
        }
    }
    Ok(lines)
}

fn one(event: &AgentEvent) -> Result<Value, Box<dyn Error>> {
    let mut updates = to_updates(event, &mut IdMap::default()).into_iter();
    Ok(update_notification("s", updates.next().ok_or("no update")?))
}

/// The frame the worker's own builder writes for the state `update` holds.
fn rebuilt(update: U<'_>) -> Result<Value, Box<dyn Error>> {
    let built = match update {
        U::Event(body) => build::event_update(&body.event, body.seq, body.child_id.as_ref()),
        U::EventGap(body) => build::gap_update(body.seq, body.dropped, body.child_id.as_ref()),
        U::Replay(body) => build::replay_update(&ReplayFrame {
            entries: &body.entries,
            from: body.from,
            replayed_to: body.replayed_to,
            last: true,
            leaf: body.leaf_id.as_deref(),
            name: body.name.as_deref(),
            goal: body.goal.as_ref(),
            todos: body.todos.as_ref(),
            context_window: body.context_window,
            child: body.child_id.as_ref(),
            stats: body.stats.as_ref(),
        }),
        U::Committed(body) => build::committed_update(body.committed).ok_or("no body")?,
        U::Config(body) => build::config_update(
            body.config_options,
            body.context_window,
            body.rewriter,
            body.extra.get("suggester").and_then(Value::as_bool),
        ),
        U::Goal(body) => build::goal_update(body.goal),
        U::Todo(body) => build::todo_update(body.list.as_ref()),
        U::Claims(body) => build::claims_update(body.claims),
        U::PlanProgress(body) => build::plan_progress_update(body.plan),
        U::Name(body) => build::name_update(body.name),
        U::Notice(body) => build::notice(body.text),
        U::DebugChanged(body) => build::debug_changed(body),
        U::DraftChanged(body) => build::draft_changed(body),
        U::TestsChanged(body) => build::tests_changed(*body),
        U::CommitChanged(body) => build::commit_changed(body),
        U::LspChanged(body) => build::lsp_changed(body),
        U::Workdir(body) => build::workdir_update(body.cwd, body.lane),
        U::Landing(landing) => return one(&AgentEvent::LandingState { landing }),
        U::SubagentUpdate(body) => {
            return one(&AgentEvent::ChildUpdate {
                update: body.update,
            });
        }
        U::ToolProgress(body) => {
            return one(&AgentEvent::ToolExecutionUpdate {
                tool_call_id: body.tool_call_id,
                tool_name: "ipython".to_owned(),
                args: serde_json::json!({}),
                partial_result: ToolResult {
                    content: vec![Content::Text {
                        text: body.text,
                        text_signature: None,
                    }],
                    details: serde_json::json!({ "stream": body.stream }),
                    usage: None,
                    added_tool_names: None,
                    terminate: None,
                },
            });
        }
        U::HeartbeatChanged(body) => build::heartbeat_changed(body.text),
        U::Compaction(body) => build::compaction_update(body.summary),
        U::PromptDropped(body) => build::prompt_dropped_update(body.message_id, body.reason),
        U::WorkerReplaced(body) => build::worker_replaced_update(body.binary, body.generation),
        U::Other(_) => return Err("an unknown update has no builder".into()),
    };
    Ok(update_notification("s", built))
}

fn update_bytes(frame: &Value) -> Result<String, Box<dyn Error>> {
    let text = serde_json::to_string(frame)?;
    let start = text
        .find("\"update\":")
        .ok_or("no update")?
        .saturating_add(9);
    let end = text.len().checked_sub(2).ok_or("short frame")?;
    Ok(text.get(start..end).ok_or("no update bytes")?.to_owned())
}

/// Dies with any `_yi/*` frame the worker writes drifting off the recorded bytes: a key renamed or
/// reordered, `dropped` or `contextWindow` crossed, a custom note's `details` or a null lost.
#[test]
fn the_worker_writes_every_recorded_update_byte_for_byte() -> TestResult {
    let mut checked = 0_usize;
    for line in fixture_lines()? {
        let typed: U<'_> = serde_json::from_str(&line)?;
        let frame = match typed {
            U::Other(_) => {
                let mut body: serde_json::Map<String, Value> = serde_json::from_str(&line)?;
                let kind = body.remove("sessionUpdate");
                let kind = kind.as_ref().and_then(Value::as_str).ok_or("no name")?;
                let custom: AcpCustomUpdate = serde_json::from_value(Value::Object(body))?;
                let kind = kind.strip_prefix("_yi/").ok_or("not a _yi name")?;
                let content = UserContent::Text(custom.text);
                let built = build::extension_of(kind, &content, custom.details.as_ref());
                update_notification("s", built)
            }
            typed => rebuilt(typed)?,
        };
        assert_eq!(update_bytes(&frame)?, line);
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, 74, "every fixture line");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/permission-closed-v1.jsonl");
    for line in std::fs::read_to_string(path)?.lines() {
        let closed: AcpPermissionClosed = serde_json::from_str(line)?;
        let frame = build::permission_closed_frame(closed.session_id, closed.request_id);
        assert_eq!(frame["method"], "_yi/permission_closed");
        assert_eq!(serde_json::to_string(&frame["params"])?, line);
    }
    Ok(())
}

#[test]
fn config_announces_suggester_availability() -> TestResult {
    for enabled in [true, false] {
        let frame = update_notification(
            "s",
            build::config_update(vec![], 128_000, None, Some(enabled)),
        );
        let update = &frame["params"]["update"];
        assert_eq!(update["suggester"], enabled);
        let decoded: U<'_> = serde_json::from_value(update.clone())?;
        assert_eq!(rebuilt(decoded)?["params"]["update"], *update);
    }
    Ok(())
}

/// Dies with the leaf or the ledger's totals riding a replay frame that is not the last: a
/// client would move its leaf mid-replay, or add the totals once per frame.
#[test]
fn only_a_replays_last_frame_carries_the_leaf_and_totals() -> TestResult {
    let stats = yi_types::wire::SessionStats::zero();
    let frame = |last| ReplayFrame {
        entries: &[],
        from: 0,
        replayed_to: 0,
        last,
        leaf: Some("e9"),
        name: None,
        goal: None,
        todos: None,
        context_window: 1000,
        child: None,
        stats: Some(&stats),
    };
    let update = |last| -> Result<Value, Box<dyn Error>> {
        let frame = update_notification("s", build::replay_update(&frame(last)));
        Ok(frame["params"]["update"].clone())
    };
    let (middle, last) = (update(false)?, update(true)?);
    assert_eq!(middle["leafId"], Value::Null);
    assert!(middle.get("stats").is_none(), "{middle}");
    assert_eq!(last["leafId"], "e9");
    assert_eq!(last["stats"]["messageCount"], 0);
    Ok(())
}

/// Dies with the idle update a run's record rides drifting off the bytes the worker wrote: a
/// record key renamed or reordered, `_meta` placed anywhere but where the record frames held it.
#[test]
fn the_worker_writes_every_recorded_turn_record_byte_for_byte() -> TestResult {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/acp/turn/idle-v1.jsonl");
    let mut checked = 0_usize;
    for line in std::fs::read_to_string(path)?.lines() {
        let recorded: Value = serde_json::from_str(line)?;
        let session = recorded["params"]["sessionId"]
            .as_str()
            .ok_or("no session")?;
        let turn =
            serde_json::from_value(recorded["params"]["update"]["_meta"]["yi"]["turn"].clone())?;
        let end = AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        };
        let mut idle = to_updates(&end, &mut IdMap::default());
        idle.iter_mut()
            .for_each(|update| build::with_turn(update, &turn));
        let idle = idle.pop().ok_or("no idle update")?;
        assert_eq!(
            serde_json::to_string(&update_notification(session, idle))?,
            line
        );
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, 5, "every recorded record");
    Ok(())
}
