#[path = "../../types/tests/support/recorded_read.rs"]
mod recorded_read;
#[path = "../../types/tests/support/repo.rs"]
mod repo;
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
#[path = "../../types/tests/support/threads.rs"]
mod threads;

use std::error::Error;

use agent_client_protocol_schema::v2 as acp;
use serde_json::{Map, Value, json};
use yi_acp::update::{IdMap, extension, replay_updates, to_updates, update_notification};
use yi_acp::{VERSION_MISMATCH_ERROR, negotiate};
use yi_types::encoding::base64;
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, AssistantMessageEvent, ToolResult};
use yi_types::message::{AgentMessage, Content, StopReason, UserContent};

type Pending = std::sync::Arc<
    std::sync::Mutex<Option<std::collections::HashMap<String, std::sync::mpsc::Sender<Value>>>>,
>;

type TestResult = Result<(), Box<dyn Error>>;

fn assistant_partial() -> AgentMessage {
    AgentMessage::Assistant {
        content: Vec::new(),
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        model: "faux-1".to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: yi_types::message::Usage::zero(),
        stop_reason: StopReason::Stop,
        raw_stop_reason: None,
        end_turn: None,
        deferred: None,
        error_message: None,
        timestamp: 0,
    }
}

#[test]
fn negotiate_serves_v2_and_rejects_v1_with_the_exact_error() -> TestResult {
    assert_eq!(negotiate(2)?, 2);
    assert_eq!(negotiate(3)?, 2, "later versions are served as v2");
    let error = negotiate(1).err().ok_or("v1 must be rejected")?;
    assert_eq!(error, VERSION_MISMATCH_ERROR);
    Ok(())
}

#[test]
fn text_deltas_become_message_chunks_with_a_stable_message_id() -> TestResult {
    let mut ids = IdMap::new(1000);
    to_updates(
        &AgentEvent::MessageStart {
            message: assistant_partial(),
        },
        &mut ids,
    );
    let delta = |text: &str| AgentEvent::MessageUpdate {
        assistant_message_event: AssistantMessageEvent::TextDelta {
            content_index: 0,
            delta: text.to_owned(),
        },
    };
    let first = to_updates(&delta("hel"), &mut ids); // codespell:ignore hel
    let second = to_updates(&delta("lo"), &mut ids);
    let id_of = |updates: &[acp::SessionUpdate]| match updates {
        [acp::SessionUpdate::AgentMessageChunk(chunk)] => Ok(chunk.message_id.clone()),
        other => Err(format!("expected one chunk, got {other:?}")),
    };
    assert_eq!(
        id_of(&first)?,
        id_of(&second)?,
        "chunks share one messageId"
    );
    let json = serde_json::to_value(&first[0])?;
    assert_eq!(json["sessionUpdate"], "agent_message_chunk");
    assert_eq!(json["content"]["type"], "text");
    assert_eq!(json["content"]["text"], "hel"); // codespell:ignore hel
    Ok(())
}

#[test]
fn agent_lifecycle_maps_to_state_updates_with_stop_reason() -> TestResult {
    let mut ids = IdMap::new(1000);
    let start = to_updates(&AgentEvent::AgentStart, &mut ids);
    assert_eq!(
        start,
        vec![acp::SessionUpdate::StateUpdate(acp::StateUpdate::Running(
            acp::RunningStateUpdate::new()
        ))]
    );
    to_updates(
        &AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Done {
                reason: StopReason::Aborted,
                message: assistant_partial(),
            },
        },
        &mut ids,
    );
    let end = to_updates(
        &AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        },
        &mut ids,
    );
    assert_eq!(
        end,
        vec![acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(
            acp::IdleStateUpdate::new().stop_reason(acp::StopReason::Cancelled)
        ))],
        "an aborted run must surface stopReason cancelled"
    );
    let json = serde_json::to_value(&end[0])?;
    assert_eq!(json["sessionUpdate"], "state_update");
    assert_eq!(json["state"], "idle");
    assert_eq!(json["stopReason"], "cancelled");
    Ok(())
}

/// The console notebook draws a cell's image from the update's content, since the
/// details record no longer carries the bytes.
#[test]
fn a_tool_result_image_reaches_the_tool_call_content() -> TestResult {
    let end = to_updates(
        &AgentEvent::ToolExecutionEnd {
            tool_call_id: "t1".to_owned(),
            tool_name: "ipython".to_owned(),
            result: ToolResult {
                content: vec![
                    Content::Text {
                        text: "attached".to_owned(),
                        text_signature: None,
                    },
                    Content::Image {
                        data: "iVBORw0KGgo=".to_owned(),
                        mime_type: "image/png".to_owned(),
                    },
                ],
                details: json!({}),
                usage: None,
                added_tool_names: None,
                terminate: None,
            },
            is_error: false,
        },
        &mut IdMap::new(1000),
    );
    let json = serde_json::to_value(&end)?;
    assert_eq!(
        json[0]["content"],
        json!([
            {"type": "content", "content": {"type": "text", "text": "attached"}},
            {"type": "content", "content": {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}},
        ])
    );
    Ok(())
}

#[test]
fn tool_execution_maps_to_tool_call_updates_and_bash_to_terminals() -> TestResult {
    let mut ids = IdMap::new(1000);
    let mut args = Map::new();
    args.insert("command".to_owned(), json!("ls"));
    let start = to_updates(
        &AgentEvent::ToolExecutionStart {
            tool_call_id: "t1".to_owned(),
            tool_name: "bash".to_owned(),
            args: Value::Object(args),
        },
        &mut ids,
    );
    let started = serde_json::to_value(&start[0])?;
    assert_eq!(started["sessionUpdate"], "tool_call_update");
    assert_eq!(started["status"], "in_progress");
    assert_eq!(started["kind"], "execute");
    assert_eq!(started["rawInput"]["command"], "ls");

    let end = to_updates(
        &AgentEvent::ToolExecutionEnd {
            tool_call_id: "t1".to_owned(),
            tool_name: "bash".to_owned(),
            result: ToolResult {
                content: vec![Content::Text {
                    text: "ok".to_owned(),
                    text_signature: None,
                }],
                details: json!({"exitCode": 0}),
                usage: None,
                added_tool_names: None,
                terminate: None,
            },
            is_error: false,
        },
        &mut ids,
    );
    let kinds: Vec<String> = end
        .iter()
        .map(|update| {
            serde_json::to_value(update).map(|json| {
                json["sessionUpdate"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
        })
        .collect::<Result<_, _>>()?;
    assert_eq!(
        kinds,
        vec![
            "terminal_output_chunk".to_owned(),
            "terminal_update".to_owned(),
            "tool_call_update".to_owned(),
        ],
        "bash results stream through the terminal vocabulary (C7)"
    );
    let chunk = serde_json::to_value(&end[0])?;
    assert_eq!(chunk["data"], base64(b"ok"));
    match &end[2] {
        acp::SessionUpdate::ToolCallUpdate(update) => {
            assert_eq!(update.status.value(), Some(&acp::ToolCallStatus::Completed));
        }
        other => return Err(format!("expected tool_call_update, got {other:?}").into()),
    }
    Ok(())
}

#[test]
fn web_search_is_an_acp_search_call() -> TestResult {
    let mut ids = IdMap::new(1000);
    let updates = to_updates(
        &AgentEvent::ToolExecutionStart {
            tool_call_id: "search-1".to_owned(),
            tool_name: "web_search".to_owned(),
            args: json!({"query": "latest Rust"}),
        },
        &mut ids,
    );
    let started = serde_json::to_value(&updates[0])?;
    assert_eq!(started["kind"], "search");
    assert_eq!(started["rawInput"]["query"], "latest Rust");
    Ok(())
}

/// Dies with a failing command drawn as completed to an ACP client: the flag no longer marks a
/// non-zero exit or a rule's verdict, so the status reads them from `details`.
#[test]
fn a_nonzero_exit_and_a_verdict_end_as_failed_tool_calls() -> TestResult {
    let mut ids = IdMap::new(1000);
    for (tool, details) in [
        ("bash", json!({"exitCode": 1})),
        ("plan", json!({"errorKind": "verdict"})),
    ] {
        let end = to_updates(
            &AgentEvent::ToolExecutionEnd {
                tool_call_id: format!("{tool}-1"),
                tool_name: tool.to_owned(),
                result: ToolResult {
                    content: vec![Content::Text {
                        text: "refused".to_owned(),
                        text_signature: None,
                    }],
                    details,
                    usage: None,
                    added_tool_names: None,
                    terminate: None,
                },
                is_error: false,
            },
            &mut ids,
        );
        let status = end.iter().find_map(|update| match update {
            acp::SessionUpdate::ToolCallUpdate(update) => update.status.value().cloned(),
            _ => None,
        });
        assert_eq!(status, Some(acp::ToolCallStatus::Failed), "{tool}: {end:?}");
    }
    Ok(())
}

#[test]
fn custom_messages_become_yi_extension_updates() -> TestResult {
    let mut ids = IdMap::new(1000);
    let updates = to_updates(
        &AgentEvent::MessageStart {
            message: AgentMessage::Custom {
                custom_type: "advisory".to_owned(),
                content: UserContent::Text("<advisory/>".to_owned()),
                display: true,
                details: None,
                timestamp: 0,
            },
        },
        &mut ids,
    );
    let json = serde_json::to_value(&updates[0])?;
    assert_eq!(
        json["sessionUpdate"], "_yi/advisory",
        "custom types map onto the _yi/ extension prefix (C9)"
    );
    assert_eq!(json["text"], "<advisory/>");
    Ok(())
}

#[test]
fn child_updates_become_a_subagent_update_notification() -> TestResult {
    let mut ids = IdMap::new(1000);
    let updates = to_updates(
        &AgentEvent::ChildUpdate {
            update: child_update(),
        },
        &mut ids,
    );
    let json = serde_json::to_value(&updates[0])?;
    assert_eq!(json["sessionUpdate"], "_yi/subagent_update");
    assert_eq!(json["id"], "sub-abc");
    assert_eq!(json["activity"], "executing");
    assert_eq!(json["toolUseCount"], 3);
    assert_eq!(json["tokenCount"], 1200);
    assert!(
        json.get("answerPreview").is_none(),
        "an absent preview stays absent on the wire: {json}"
    );
    Ok(())
}

/// The hand-built frame is the wire the serde types spell, for extensions and standard kinds.
#[test]
fn update_notifications_match_the_serde_wire_shape() -> TestResult {
    let updates = [
        extension(
            "_yi/replay",
            [("entries", json!([{"a": 1}])), ("from", json!(0))],
        ),
        acp::SessionUpdate::StateUpdate(acp::StateUpdate::Running(acp::RunningStateUpdate::new())),
    ];
    for update in updates {
        let expected = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": serde_json::to_value(acp::UpdateSessionNotification::new(
                "s1",
                update.clone(),
            ))?,
        });
        assert_eq!(update_notification("s1", update), expected);
    }
    Ok(())
}

#[test]
fn replay_walks_entries_into_full_message_updates() -> TestResult {
    let entries = vec![
        Entry::Message {
            id: "e1".to_owned(),
            message: AgentMessage::user_input(UserContent::Text("fix the bug".to_owned()), 0),
            terminate: None,
            parent_id: None,
            seq: 1,
            timestamp: 0,
        },
        Entry::Compaction {
            id: "e2".to_owned(),
            summary: "earlier work".to_owned(),
            retained_tail: Vec::new(),
            tokens_before: 10,
            details: None,
            usage: None,
            parent_id: Some("e1".to_owned()),
            seq: 2,
            timestamp: 0,
        },
    ];
    let mut ids = IdMap::new(1000);
    let updates = replay_updates(&entries, &mut ids);
    let first = serde_json::to_value(&updates[0])?;
    assert_eq!(first["sessionUpdate"], "user_message");
    assert_eq!(first["content"][0]["text"], "fix the bug");
    let second = serde_json::to_value(&updates[1])?;
    assert_eq!(second["sessionUpdate"], "_yi/compaction");
    assert_eq!(second["summary"], "earlier work");
    Ok(())
}

#[test]
fn a_reconciled_answer_projection_replays_as_a_custom_update() -> TestResult {
    let projection = AgentMessage::Custom {
        custom_type: "answer_projection".to_owned(),
        content: UserContent::Text(String::new()),
        display: false,
        details: Some(json!({
            "target": "e1",
            "base": "e1",
            "candidate": "e2",
            "outcome": "revised",
        })),
        timestamp: 0,
    };
    let entry = Entry::Message {
        id: "projection-1".to_owned(),
        message: projection.clone(),
        terminate: None,
        parent_id: None,
        seq: 1,
        timestamp: 0,
    };
    let live = to_updates(
        &AgentEvent::MessageStart {
            message: projection,
        },
        &mut IdMap::new(1000),
    );
    let replayed = replay_updates(&[entry], &mut IdMap::new(1000));
    assert_eq!(
        serde_json::to_value(&live)?,
        serde_json::to_value(&replayed)?
    );
    let json = serde_json::to_value(&replayed[0])?;
    assert_eq!(json["sessionUpdate"], "_yi/answer_projection");
    assert_eq!(json["details"]["target"], "e1");
    assert_eq!(json["details"]["candidate"], "e2");
    Ok(())
}

/// Dies with host notices sent as `user_message`: a stock client drew "[subagent writer
/// finished]" as if the user had typed it, live and on replay. Dies too with the notice as a
/// custom update no stock client decodes, and with a prompt typed before D25 replayed as a notice.
/// #946 Q4: a compaction note reaches an ACP client as the host notice it always was, live and
/// on replay, not as a `_yi/compaction_notice` extension a third-party client drops.
#[test]
fn a_compaction_notice_reaches_the_client_as_a_host_notice() -> TestResult {
    let note = AgentMessage::host_note(
        yi_runtime::compaction::COMPACTION_NOTICE,
        "[compaction failed: upstream 529]".to_owned(),
        0,
    );
    let live = to_updates(
        &AgentEvent::MessageStart {
            message: note.clone(),
        },
        &mut IdMap::new(1000),
    );
    let entry = Entry::Message {
        id: "e1".to_owned(),
        message: note,
        terminate: None,
        parent_id: None,
        seq: 1,
        timestamp: yi_types::message::ATTRIBUTED_SINCE_MS,
    };
    let replayed = replay_updates(&[entry], &mut IdMap::new(1000));
    assert_eq!((live.len(), replayed.len()), (1, 1));
    for update in live.iter().chain(&replayed) {
        let json = serde_json::to_value(update)?;
        assert_eq!(json["sessionUpdate"], "agent_message", "{json}");
        assert_eq!(
            json["content"][0]["text"], "[compaction failed: upstream 529]",
            "{json}"
        );
        assert_eq!(
            json["content"][0]["_meta"]["yi"]["hostNotice"], true,
            "{json}"
        );
    }
    Ok(())
}

#[test]
fn a_host_notice_is_never_a_user_message() -> TestResult {
    let notice = AgentMessage::host_text(
        yi_types::message::HostSource::Lifecycle,
        "[subagent writer finished]",
        0,
    );
    let live = to_updates(
        &AgentEvent::MessageStart {
            message: notice.clone(),
        },
        &mut IdMap::new(1000),
    );
    let entry = Entry::Message {
        id: "e1".to_owned(),
        message: notice,
        terminate: None,
        parent_id: None,
        seq: 1,
        timestamp: yi_types::message::ATTRIBUTED_SINCE_MS,
    };
    let replayed = replay_updates(&[entry], &mut IdMap::new(1000));
    for update in live.iter().chain(&replayed) {
        let json = serde_json::to_value(update)?;
        assert_eq!(json["sessionUpdate"], "agent_message", "{json}");
        let block = &json["content"][0];
        assert_eq!(block["type"], "text", "{json}");
        assert_eq!(block["text"], "[subagent writer finished]", "{json}");
        assert_eq!(block["_meta"]["yi"]["hostNotice"], true, "{json}");
    }
    assert_eq!((live.len(), replayed.len()), (1, 1));
    // A line from a session written on 2026-08-30, before any message carried an attribution.
    let typed = r#"{"kind":"entry","lane":"main","type":"message","id":"01a03699-7a72-77dd-893e-6a5a2644e7e9","message":{"role":"user","content":"hello","timestamp":0},"parentId":null,"seq":1,"timestamp":1787622423154}"#;
    let typed: Entry = serde_json::from_str(typed)?;
    let replayed = serde_json::to_value(replay_updates(&[typed], &mut IdMap::new(1000)))?;
    assert_eq!(replayed[0]["sessionUpdate"], "user_message", "{replayed}");
    Ok(())
}

/// A client keys its answer on these option ids and kinds; zero, one and two grants keep them.
#[test]
fn permission_options_keep_their_bytes_for_zero_one_and_two_grants() -> TestResult {
    use std::sync::{Arc, Mutex};
    let grant = |label: &str| yi_runtime::Grant {
        kind: yi_types::permission::RuleKind::FileMutation,
        canonical: label.to_owned(),
        label: label.to_owned(),
    };
    let grants = [
        grant("edits under src"),
        grant("edits anywhere in this tree"),
    ];
    let option =
        |id: &str, name: &str, kind: &str| json!({"optionId": id, "name": name, "kind": kind});
    let once = option("allow_once", "Allow once", "allow_once");
    let reject = option("reject_once", "Reject", "reject_once");
    let always = |id: &str, name: &str| option(id, name, "allow_always");
    let first = always("allow_always", "Always allow edits under src");
    let expected = [
        json!([once, always("allow_always", "Always allow"), reject]),
        json!([once, first, reject]),
        json!([
            once,
            first,
            always("allow_always_1", "Always allow edits anywhere in this tree"),
            reject
        ]),
    ];
    for (count, expected) in expected.iter().enumerate() {
        let pending: Pending = Arc::new(Mutex::new(Some(std::collections::HashMap::new())));
        let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let (route, record) = (Arc::clone(&pending), Arc::clone(&seen));
        let sink: yi_acp::LineSink = Arc::new(move |frame: &Value| {
            if let Ok(mut log) = record.lock() {
                log.push(frame.clone());
            }
            let id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
            if let Some(sender) = route
                .lock()
                .ok()
                .and_then(|map| map.as_ref()?.get(id).cloned())
            {
                let _ = sender.send(json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}}));
            }
        });
        let asker = yi_acp::bridge_asker("s1".to_owned(), sink, pending);
        asker(&yi_runtime::PermissionAsk {
            title: "write requires permission",
            description: "overwrite /repo/src/lib.rs",
            patch: None,
            changes: &[],
            grants: grants.get(..count).ok_or("grants")?,
            tool_call_id: None,
            stop: None,
            agent: None,
        });
        let log = seen.lock().map_err(|error| error.to_string())?;
        let request = log.first().ok_or("no request")?;
        assert_eq!(&request["params"]["options"], expected, "{count} grants");
    }
    Ok(())
}

#[test]
fn permission_bridge_writes_the_request_and_maps_the_selected_outcome() -> TestResult {
    use std::sync::{Arc, Mutex};
    let pending: Pending = Arc::new(Mutex::new(Some(std::collections::HashMap::new())));
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let route = Arc::clone(&pending);
    let record = Arc::clone(&seen);
    let sink: yi_acp::LineSink = Arc::new(move |frame: &Value| {
        if let Ok(mut log) = record.lock() {
            log.push(frame.clone());
        }
        let Some(id) = frame.get("id").and_then(Value::as_str) else {
            return;
        };
        let sender = route
            .lock()
            .ok()
            .and_then(|map| map.as_ref()?.get(id).cloned());
        if let Some(sender) = sender {
            let _ = sender.send(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {"outcome": {"outcome": "selected", "optionId": "allow_always_1"}},
            }));
        }
    });
    let asker = yi_acp::bridge_asker("s1".to_owned(), sink, Arc::clone(&pending));
    let changes = [std::path::PathBuf::from("/repo/src/lib.rs")];
    let grant = |label: &str| yi_runtime::Grant {
        kind: yi_types::permission::RuleKind::FileMutation,
        canonical: label.to_owned(),
        label: label.to_owned(),
    };
    let grants = [
        grant("edits under src"),
        grant("edits anywhere in this tree"),
    ];
    let outcome = asker(&yi_runtime::PermissionAsk {
        title: "write requires permission",
        description: "overwrite /repo/src/lib.rs",
        patch: Some("--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n"),
        changes: &changes,
        grants: &grants,
        tool_call_id: None,
        stop: None,
        agent: None,
    });
    assert!(
        matches!(outcome, yi_runtime::AskOutcome::AllowAlways(1)),
        "allow_always_1 must keep the second grant, got {outcome:?}"
    );
    let log = seen.lock().map_err(|error| error.to_string())?;
    let request = log
        .first()
        .ok_or("the request must be written before blocking")?;
    assert_eq!(request["method"], "session/request_permission");
    assert_eq!(request["params"]["sessionId"], "s1");
    assert_eq!(request["params"]["title"], "write requires permission");
    let diff = &request["params"]["subject"]["toolCall"]["content"][0];
    assert_eq!(
        diff["changes"][0],
        json!({"operation": "add", "path": "/repo/src/lib.rs"}),
        "C7: the paths the call would touch travel with the request"
    );
    assert!(
        diff["patch"]["text"]
            .as_str()
            .is_some_and(|patch| patch.contains("+new")),
        "C7: the T13 patch is structured content, not prose in the description: {request}"
    );
    assert_eq!(request["params"]["options"][0]["kind"], "allow_once");
    let names: Vec<&str> = request["params"]["options"]
        .as_array()
        .ok_or("options")?
        .iter()
        .filter_map(|option| option["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Allow once",
            "Always allow edits under src",
            "Always allow edits anywhere in this tree",
            "Reject"
        ]
    );
    assert!(
        pending
            .lock()
            .map_err(|error| error.to_string())?
            .as_ref()
            .is_some_and(std::collections::HashMap::is_empty),
        "the pending entry must be cleaned up after the answer"
    );
    Ok(())
}

fn tool_result() -> yi_types::event::ToolResult {
    yi_types::event::ToolResult {
        content: vec![Content::Text {
            text: "ok".to_owned(),
            text_signature: None,
        }],
        details: serde_json::json!({"patch": "+x"}),
        usage: None,
        added_tool_names: None,
        terminate: None,
    }
}

fn child_update() -> yi_types::subagent::ChildUpdate {
    yi_types::subagent::ChildUpdate {
        id: yi_types::subagent::ChildId("sub-abc".to_owned()),
        name: "sweeper".to_owned(),
        status: yi_types::subagent::ChildStatus::Running,
        activity: yi_types::subagent::ChildActivity::Executing,
        tool_use_count: 3,
        token_count: 1200,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    }
}

/// One sample per `AgentEvent` variant, so a variant added later fails here first.
fn every_event() -> Vec<AgentEvent> {
    let user = AgentMessage::user_input(UserContent::Text("sanity".to_owned()), 0);
    vec![
        AgentEvent::AgentStart,
        AgentEvent::AgentEnd {
            messages: vec![assistant_partial()],
            reason: None,
        },
        AgentEvent::TurnStart,
        AgentEvent::TurnEnd {
            message: assistant_partial(),
            tool_results: vec![user.clone()],
        },
        AgentEvent::MessageStart {
            message: user.clone(),
        },
        AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::TextDelta {
                content_index: 0,
                delta: "faux: ".to_owned(),
            },
        },
        AgentEvent::MessageEnd {
            message: assistant_partial(),
        },
        AgentEvent::ToolExecutionStart {
            tool_call_id: "call_1".to_owned(),
            tool_name: "bash".to_owned(),
            args: serde_json::json!({"cmd": "ls"}),
        },
        AgentEvent::ToolExecutionUpdate {
            tool_call_id: "call_1".to_owned(),
            tool_name: "bash".to_owned(),
            args: serde_json::json!({"cmd": "ls"}),
            partial_result: tool_result(),
        },
        AgentEvent::ToolExecutionEnd {
            tool_call_id: "call_1".to_owned(),
            tool_name: "bash".to_owned(),
            result: tool_result(),
            is_error: false,
        },
        AgentEvent::PermissionRequested {
            tool_call_id: "call_1".to_owned(),
            title: "run ls".to_owned(),
            description: "lists the tree".to_owned(),
        },
        AgentEvent::PermissionResolved {
            tool_call_id: "call_1".to_owned(),
            allowed: true,
        },
        AgentEvent::ChildUpdate {
            update: child_update(),
        },
    ]
}

/// `_yi/event` carries the runtime event verbatim: what the console decodes is what
/// solo's reducer would have received in-process, for every variant.
#[test]
fn yi_event_round_trips_every_variant() -> TestResult {
    let child = yi_types::subagent::ChildId("sub-1".to_owned());
    for (n, event) in every_event().into_iter().enumerate() {
        let seq = u64::try_from(n)?;
        let update = yi_acp::update::event_update(&event, seq, Some(&child));
        let wire = serde_json::to_value(acp::UpdateSessionNotification::new("s", update))?;
        let back: acp::UpdateSessionNotification = serde_json::from_value(wire)?;
        let acp::SessionUpdate::Other(extension) = back.update else {
            return Err("an event update must decode as an extension".into());
        };
        assert_eq!(extension.session_update, "_yi/event");
        assert_eq!(extension.fields["seq"], seq);
        assert_eq!(extension.fields["childId"], "sub-1");
        let decoded: AgentEvent = serde_json::from_value(extension.fields["event"].clone())?;
        assert_eq!(decoded, event, "variant {n} changed across the wire");
    }
    let parent = serde_json::to_value(yi_acp::update::event_update(
        &AgentEvent::AgentStart,
        0,
        None,
    ))?;
    assert!(
        parent.get("childId").is_none(),
        "the parent stream carries no childId key: {parent}"
    );
    Ok(())
}

/// Dies with `used` copied from the reply: a provider that sent no usage object told every
/// client the context had emptied.
#[test]
fn a_reply_without_usage_reports_no_context_figure() -> TestResult {
    let mut ids = IdMap::new(1000);
    let mut message = assistant_partial();
    if let AgentMessage::Assistant { usage, .. } = &mut message {
        usage.unknown = true;
    }
    let updates = to_updates(&AgentEvent::MessageEnd { message }, &mut ids);
    assert!(
        !updates
            .iter()
            .any(|update| matches!(update, acp::SessionUpdate::UsageUpdate(_))),
        "{updates:?}"
    );
    Ok(())
}

/// Dies with every unanswerable line called uncommitted and the hunks past the cap dropped
/// unnamed: a stale patch or a non-repo read as work not yet committed.
#[test]
fn why_names_an_uncommitted_line_the_real_error_and_the_lines_past_its_cap() -> TestResult {
    let repo = scratch::Scratch::new("yi-acp-why")?;
    repo::init_repo(&repo)?;
    let text: String = (1..=10).map(|n| format!("line {n}\n")).collect();
    std::fs::write(repo.join("a.rs"), &text)?;
    repo::git(&repo, &["add", "a.rs"])?;
    repo::git(&repo, &["commit", "-q", "-m", "Add a"])?;
    std::fs::write(repo.join("a.rs"), format!("{text}línea once\n"))?;
    let asked = [11, 1, 40, 2, 3, 4, 5, 6, 7, 8];
    let nobody = |_: u32| Ok(None);
    let reply = yi_acp::review::why_answers(&repo, "a.rs", &asked, &nobody);
    let answers = reply["answers"].as_array().ok_or("no answers")?;
    assert_eq!(answers.len(), yi_acp::review::WHY_LINES);
    assert_eq!(answers[0]["uncommitted"], true, "{reply}");
    assert_eq!(answers[1]["subject"], "Add a", "{reply}");
    let error = answers[2]["error"].as_str().ok_or("line 40 answered")?;
    assert!(!error.contains("not committed"), "{error}");
    assert_eq!(reply["unasked"], json!([7, 8]));
    let outside = scratch::Scratch::new("yi-acp-why-bare")?;
    let bare = yi_acp::review::why_answers(&outside, "a.rs", &[1], &nobody);
    let error = bare["answers"][0]["error"]
        .as_str()
        .ok_or("a bare dir answered")?;
    assert!(error.contains("not a git repository"), "{error}");
    Ok(())
}

/// Dies with a file no commit holds answered by git's own failure and its timeline never asked:
/// one not told to git, one it ignores, one in a repository with no commit, and one in no
/// repository.
#[test]
fn who_wrote_a_file_git_does_not_hold_is_asked_of_its_timeline() -> TestResult {
    let dir = scratch::Scratch::new("yi-acp-why-unheld")?;
    for case in ["untracked", "ignored", "no-commit", "no-repository"] {
        let root = dir.join(case);
        std::fs::create_dir_all(&root)?;
        match case {
            "no-repository" => {}
            "no-commit" => repo::git(&root, &["init", "-q"])?,
            _ => {
                repo::init_repo(&root)?;
                std::fs::write(root.join(".gitignore"), "ignored\n")?;
                repo::git(&root, &["add", "."])?;
                repo::git(&root, &["commit", "-q", "-m", "Start"])?;
            }
        }
        std::fs::write(root.join(case), "one\n")?;
        let known = |line: u32| match line {
            1 => Ok(Some(yi_types::history::HistoryRow::default())),
            _ => Err("Not known: looked back 200 changes (WHY_ROWS 200)".to_owned()),
        };
        let reply = yi_acp::review::why_answers(&root, case, &[1, 2], &known);
        let answers = &reply["answers"];
        assert_eq!(answers[0]["uncommitted"], true, "{case}: {reply}");
        assert!(answers[0]["by"].is_object(), "{case}: {reply}");
        let note = answers[1]["note"].as_str().unwrap_or_default();
        assert!(note.starts_with("Not known"), "{case}: {reply}");
    }
    Ok(())
}

fn recorded_result(index: u64, text: &str) -> Result<Entry, Box<dyn Error>> {
    Ok(Entry::Message {
        id: format!("e{index}"),
        message: serde_json::from_value(recorded_read::recorded_read(|_| text.to_owned())?)?,
        terminate: None,
        parent_id: None,
        seq: index,
        timestamp: 0,
    })
}

fn sizes(frames: &[&[Entry]]) -> Result<Vec<usize>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    for frame in frames {
        let mut total = 0;
        for entry in *frame {
            total += serde_json::to_vec(entry)?.len();
        }
        bytes.push(total);
    }
    Ok(bytes)
}

/// The console's reader drops a frame past 32 MiB and re-dials; replay closes a frame at 512
/// entries or 8 MiB serialized, at each limit exactly and one past it.
#[test]
fn replay_frames_close_at_the_entry_and_byte_limits() -> TestResult {
    use yi_acp::replay::{REPLAY_BYTES, REPLAY_CHUNK, frames};
    let small: Vec<Entry> = (0..=REPLAY_CHUNK as u64)
        .map(|index| recorded_result(index, "1:def greet(name):"))
        .collect::<Result<_, _>>()?;
    let lens = |frames: Vec<&[Entry]>| frames.iter().map(|frame| frame.len()).collect::<Vec<_>>();
    assert_eq!(lens(frames(&small[..REPLAY_CHUNK])), [REPLAY_CHUNK]);
    assert_eq!(lens(frames(&small)), [REPLAY_CHUNK, 1]);
    assert_eq!(
        lens(frames(&[])),
        [0],
        "an empty tail is one frame, which carries the leaf"
    );

    let overhead = serde_json::to_vec(&recorded_result(0, "")?)?.len();
    let half = REPLAY_BYTES / 2 - overhead;
    let fits = [
        recorded_result(0, &"x".repeat(half))?,
        recorded_result(1, &"x".repeat(half))?,
    ];
    assert_eq!(
        sizes(&frames(&fits))?,
        [REPLAY_BYTES],
        "two entries that fill the budget"
    );
    let over = [fits[0].clone(), recorded_result(1, &"x".repeat(half + 1))?];
    let split = frames(&over);
    assert_eq!(
        lens(split.clone()),
        [1, 1],
        "one byte past the budget starts a frame"
    );
    assert!(sizes(&split)?.iter().all(|bytes| *bytes <= REPLAY_BYTES));
    let alone = [recorded_result(0, &"x".repeat(REPLAY_BYTES))?];
    assert_eq!(
        lens(frames(&alone)),
        [1],
        "an entry past the budget is sent whole"
    );
    Ok(())
}

/// Dies with a block a newer build wrote replayed to an editor as nothing: an ACP client drew a
/// user prompt and a reply with no sign a block was there, where the TUI drew the notice.
#[test]
fn a_replayed_block_this_build_cannot_read_reaches_the_client_as_its_notice() -> TestResult {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../types/tests/fixtures/v4-unknown-content.jsonl"
    );
    let mut entries = Vec::new();
    for line in std::fs::read_to_string(fixture)?.lines().skip(1) {
        if let yi_types::wire::Mutation::Entry { entry, .. } = serde_json::from_str(line)? {
            entries.push(entry);
        }
    }
    let replayed = serde_json::to_string(&replay_updates(&entries, &mut IdMap::new(1000)))?;
    let notices = replayed.matches(yi_types::message::UNREAD_CONTENT).count();
    assert_eq!(
        notices, 3,
        "the prompt's and the reply's two; replay sends no tool results: {replayed}"
    );
    assert!(!replayed.contains("webSearchToolResult"), "{replayed}");
    Ok(())
}

#[test]
fn an_unanswered_ask_is_released_when_its_session_is_stopped() -> TestResult {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let pending: Pending = Arc::new(Mutex::new(Some(std::collections::HashMap::new())));
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stopped);
    let stop: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || flag.load(Ordering::SeqCst));
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let sink: yi_acp::LineSink = Arc::new(move |frame: &Value| {
        if let Ok(mut frames) = record.lock() {
            frames.push(frame.clone());
        }
    });
    let asker = yi_acp::bridge_asker("s1".to_owned(), sink, Arc::clone(&pending));
    let raise = stopped.clone();
    let stopper = crate::threads::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        raise.store(true, Ordering::SeqCst);
    });
    let outcome = asker(&yi_runtime::PermissionAsk {
        title: "bash requires permission",
        description: "run a command",
        patch: None,
        changes: &[],
        grants: &[],
        tool_call_id: None,
        stop: Some(&stop),
        agent: None,
    });
    stopper.join().map_err(|_| "stopper panicked")?;
    assert!(matches!(outcome, yi_runtime::AskOutcome::Reject));
    let left = pending.lock().map_err(|e| e.to_string())?;
    assert!(
        left.as_ref()
            .is_some_and(std::collections::HashMap::is_empty)
    );
    let frames = seen.lock().map_err(|e| e.to_string())?;
    let closed = frames
        .iter()
        .find(|frame| frame["method"] == "_yi/permission_closed")
        .ok_or("stopped ask did not close its ACP request")?;
    assert_eq!(closed["params"]["sessionId"], "s1");
    assert_eq!(closed["params"]["requestId"], "perm_s1_1");
    Ok(())
}

#[test]
fn a_childs_ask_names_the_child_and_the_roots_does_not() -> TestResult {
    use std::sync::{Arc, Mutex};
    let pending: Pending = Arc::new(Mutex::new(Some(std::collections::HashMap::new())));
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&seen);
    let sink: yi_acp::LineSink = Arc::new(move |frame: &Value| {
        if let Ok(mut log) = record.lock() {
            log.push(frame.clone());
        }
    });
    let release: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| true);
    let asker = yi_acp::bridge_asker("s1".to_owned(), sink, pending);
    for agent in [Some("sub-655c3f0b"), None] {
        asker(&yi_runtime::PermissionAsk {
            title: "ipython requires permission",
            description: "tool invocation is not read-only: ipython",
            patch: None,
            changes: &[],
            grants: &[],
            tool_call_id: None,
            stop: Some(&release),
            agent,
        });
    }
    let log = seen.lock().map_err(|error| error.to_string())?;
    let asks: Vec<&Value> = log
        .iter()
        .filter(|frame| frame["method"] == "session/request_permission")
        .collect();
    assert_eq!(
        asks[0]["params"]["_meta"]["yi"]["asker"]["childId"],
        "sub-655c3f0b"
    );
    assert!(asks[1]["params"].get("_meta").is_none(), "{}", asks[1]);
    Ok(())
}

/// A sink that records each frame and answers a request with `reply`, when it has one.
fn showing(pending: &Pending, reply: Option<Value>) -> (yi_acp::LineSink, Seen) {
    let seen: Seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (route, record) = (std::sync::Arc::clone(pending), std::sync::Arc::clone(&seen));
    let sink: yi_acp::LineSink = std::sync::Arc::new(move |frame: &Value| {
        if let Ok(mut log) = record.lock() {
            log.push(frame.clone());
        }
        let id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
        let sender = route
            .lock()
            .ok()
            .and_then(|map| map.as_ref()?.get(id).cloned());
        if let (Some(sender), Some(reply)) = (sender, reply.clone()) {
            let mut answer = json!({"jsonrpc": "2.0", "id": id});
            if let (Some(answer), Some(reply)) = (answer.as_object_mut(), reply.as_object()) {
                answer.extend(reply.clone());
            }
            let _ = sender.send(answer);
        }
    });
    (sink, seen)
}

type Seen = std::sync::Arc<std::sync::Mutex<Vec<Value>>>;

fn show_ask(address: &str) -> yi_runtime::ShowAsk<'_> {
    yi_runtime::ShowAsk {
        stop: None,
        address,
        cwd: std::path::Path::new("/repo"),
        strength: yi_types::acp::AcpShowStrength::Front,
    }
}

/// The request is written before the wait, names the session, the address as the model
/// wrote it and the strength, and the client's answer comes back as it was given.
#[test]
fn show_bridge_writes_the_request_and_reads_the_clients_answer() -> TestResult {
    use yi_types::acp::{AcpShowOutcome, AcpShowResult};
    let pending: Pending = std::sync::Arc::new(std::sync::Mutex::new(Some(
        std::collections::HashMap::new(),
    )));
    let reply = json!({"result": {"outcome": "tab", "note": "The user is typing there."}});
    let (sink, seen) = showing(&pending, Some(reply));
    let shower = yi_acp::bridge_shower("s1".to_owned(), sink, pending.clone(), 20);
    let answer = shower(&show_ask("src/main.rs:12"));
    let want = AcpShowResult {
        outcome: AcpShowOutcome::Tab,
        note: Some("The user is typing there.".to_owned()),
    };
    assert_eq!(answer, Some(want));
    let log = seen.lock().map_err(|error| error.to_string())?;
    let request = log.first().ok_or("no request was written")?;
    assert_eq!(request["method"], "_yi/show");
    assert_eq!(
        request["params"],
        json!({"sessionId": "s1", "address": "src/main.rs:12", "cwd": "/repo", "strength": "front"})
    );
    let left = pending.lock().map_err(|error| error.to_string())?;
    assert!(left.as_ref().is_some_and(|asks| asks.is_empty()));
    Ok(())
}

/// Dies with a hand-off the client never sees as `_yi/handoff`, a line it would type other than
/// the one the runtime composed, or a pane's answer lost on the way back.
#[test]
fn handoff_bridge_writes_the_request_and_reads_the_clients_answer() -> TestResult {
    use yi_types::acp::AcpHandoffResult;
    let pending: Pending = std::sync::Arc::new(std::sync::Mutex::new(Some(
        std::collections::HashMap::new(),
    )));
    let reply = json!({"result": {"opened": false, "note": "No terminal pane here."}});
    let (sink, seen) = showing(&pending, Some(reply));
    let passer = yi_acp::bridge_passer("s1".to_owned(), sink, pending.clone(), 20);
    let ask = yi_runtime::HandoffAsk {
        stop: None,
        handoff: yi_runtime::HandoffId(7),
        line: "gh auth login; exit",
        cwd: std::path::Path::new("/repo"),
    };
    let want = AcpHandoffResult {
        opened: false,
        note: Some("No terminal pane here.".to_owned()),
    };
    assert_eq!(passer(&ask), Some(want));
    let log = seen.lock().map_err(|error| error.to_string())?;
    let request = log.first().ok_or("no request was written")?;
    assert_eq!(request["method"], "_yi/handoff");
    assert_eq!(
        request["params"],
        json!({"sessionId": "s1", "handoff": 7, "line": "gh auth login; exit", "cwd": "/repo"})
    );
    Ok(())
}

/// A show never holds a turn: with no answer it gives up after its polls, an error from a
/// client that cannot show is no answer either, and a stopped session releases it at once.
#[test]
fn a_show_with_no_answer_gives_up_and_leaves_nothing_waiting() -> TestResult {
    use std::sync::{Arc, Mutex};
    let pending: Pending = Arc::new(Mutex::new(Some(std::collections::HashMap::new())));
    // A wait that never ends fails here in ten seconds, where it would hang the suite.
    let within = |shower: yi_runtime::Shower, stopped: bool| {
        let (done, waited) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
            let stop: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| true);
            let ask = yi_runtime::ShowAsk {
                stop: stopped.then_some(&stop),
                ..show_ask("a.rs")
            };
            let _ = done.send(shower(&ask));
        });
        let limit = std::time::Duration::from_secs(10);
        waited.recv_timeout(limit).map_err(|_| "still waiting")
    };
    let (silent, _) = showing(&pending, None);
    let shower = yi_acp::bridge_shower("s1".to_owned(), silent, pending.clone(), 2);
    assert_eq!(within(shower, false), Ok(None), "nobody answered");
    let refusal = json!({"error": {"code": -32601, "message": "Method not found"}});
    let (deaf, _) = showing(&pending, Some(refusal));
    let shower = yi_acp::bridge_shower("s1".to_owned(), deaf, pending.clone(), 20);
    assert_eq!(within(shower, false), Ok(None), "an error is no answer");
    let (silent, _) = showing(&pending, None);
    let shower = yi_acp::bridge_shower("s1".to_owned(), silent, pending.clone(), 100_000);
    assert_eq!(within(shower, true), Ok(None), "the session was stopped");
    let left = pending.lock().map_err(|error| error.to_string())?;
    assert!(left.as_ref().is_some_and(|asks| asks.is_empty()));
    Ok(())
}

/// A standard-ACP client sees a running tool's output as `_yi/tool_progress` chunks keyed by
/// its call id; the same event still rides `_yi/event` verbatim (#2286).
#[test]
fn a_tool_execution_update_projects_to_tool_progress() -> TestResult {
    let event = AgentEvent::ToolExecutionUpdate {
        tool_call_id: "call_1".to_owned(),
        tool_name: "ipython".to_owned(),
        args: serde_json::json!({}),
        partial_result: yi_types::event::ToolResult {
            content: vec![yi_types::message::Content::Text {
                text: "héllo\n".to_owned(),
                text_signature: None,
            }],
            details: serde_json::json!({"stream": "stdout"}),
            usage: None,
            added_tool_names: None,
            terminate: None,
        },
    };
    let mut ids = yi_acp::update::IdMap::default();
    let updates = yi_acp::update::to_updates(&event, &mut ids);
    let wire = yi_acp::update::update_notification("s", updates.into_iter().next().ok_or("none")?);
    let update = &wire["params"]["update"];
    assert_eq!(update["sessionUpdate"], "_yi/tool_progress");
    assert_eq!(update["toolCallId"], "call_1");
    assert_eq!(update["text"], "héllo\n");
    assert_eq!(update["stream"], "stdout");
    Ok(())
}

/// Dies with a resume painted chunk by chunk: the daemon computed the frame's `last` flag but
/// never put it on the wire, so a console treated every chunk as the final one.
#[test]
fn only_the_final_replay_frame_is_marked_last() -> TestResult {
    let entries: Vec<Entry> = Vec::new();
    let frame = |last| yi_acp::update::ReplayFrame {
        entries: &entries,
        from: 0,
        replayed_to: 0,
        last,
        leaf: None,
        name: None,
        goal: None,
        todos: None,
        context_window: 0,
        child: None,
        stats: None,
    };
    let first =
        yi_acp::update::update_notification("s", yi_acp::update::replay_update(&frame(false)));
    assert_eq!(first["params"]["update"]["last"], false, "{first}");
    let last =
        yi_acp::update::update_notification("s", yi_acp::update::replay_update(&frame(true)));
    assert!(
        last["params"]["update"].get("last").is_none(),
        "the final frame omits last for older clients: {last}"
    );
    Ok(())
}

/// Dies with a daemon no one talks to never sweeping again: only a session's start did, and one
/// that ran for weeks kept all its deleted sessions left.
#[test]
fn an_idle_daemon_keeps_sweeping() -> TestResult {
    use std::io::{Read as _, Write as _};
    use std::time::{Duration, Instant};
    let scratch = scratch::Scratch::new("yi-daemon-sweep")?;
    let home = scratch.home()?;
    let socket = scratch.unix_socket("d.sock");
    let options = yi_acp::daemon::DaemonOptions {
        socket: socket.clone(),
        worker_args: Vec::new(),
        agent_version: String::new(),
        session_dir: home.join(".yi/sessions"),
        home: home.clone(),
        adopt: false,
        upgrade_when_stale: false,
        relay: None,
    };
    let old = home.join(".yi/exports/old.html");
    std::fs::create_dir_all(home.join(".yi/exports"))?;
    let served = crate::threads::spawn(move || {
        // A paused clock moves on by itself while all wait, so its ticks are not waited for.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build();
        runtime.map(|runtime| yi_acp::daemon::run_daemon(options, runtime))
    });
    let swept = (1..=2).try_for_each(|round| -> TestResult {
        std::fs::write(&old, "x")?;
        std::fs::File::open(&old)?.set_modified(days_ago(8))?;
        let deadline = Instant::now() + Duration::from_secs(25);
        while old.exists() {
            if Instant::now() > deadline {
                return Err(format!("sweep {round} never came").into());
            }
            if let Ok(stamp) = std::fs::File::open(home.join(".yi/retention.stamp")) {
                stamp.set_modified(days_ago(1))?;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    });
    let mut client = std::os::unix::net::UnixStream::connect(&socket)?;
    client.write_all(b"{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"_yi/shutdown\"}\n")?;
    let _closed = client.read_to_end(&mut Vec::new());
    assert_eq!(served.join().map_err(|_| "the daemon panicked")??, 0);
    swept
}

#[expect(
    clippy::disallowed_methods,
    reason = "the sweep reads real ages, so the fixture sets real ones"
)]
fn days_ago(days: u64) -> std::time::SystemTime {
    std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 3600)
}
