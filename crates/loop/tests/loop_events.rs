use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Receiver;
use yi_ai::faux::{
    FAUX_API, FAUX_MODEL_ID, FAUX_PROVIDER, faux_assistant_message, faux_text, faux_thinking,
    faux_tool_call, stream_with_deltas, zero_usage,
};
use yi_loop::interrupt::InterruptSignal;
use yi_loop::tool::{AgentTool, ToolFuture, ToolOutcome, error_tool_result};
use yi_loop::{ExecutionMode, LoopConfig, LoopContext, run_loop};
use yi_types::event::{AgentEvent, AssistantMessageEvent, RunEnd};
use yi_types::message::{AgentMessage, StopReason, UserContent};
use yi_types::model::{LlmContext, Model, ModelCost, ToolChoice, ToolDef};

fn faux_model() -> Model {
    Model {
        id: FAUX_MODEL_ID.to_owned(),
        name: "Faux Model".to_owned(),
        api: FAUX_API.to_owned(),
        provider: FAUX_PROVIDER.to_owned(),
        base_url: "http://localhost:0".to_owned(),
        reasoning: false,
        input: vec!["text".to_owned()],
        cost: ModelCost::free(),
        context_window: 128_000,
        max_tokens: 16_384,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    }
}

/// The cut's re-drive as the model reads it: runtime context under its own name.
fn fenced_redrive() -> String {
    format!(
        "<yi_internal_context source=\"length_redrive\">\n{}\n</yi_internal_context>",
        yi_loop::LENGTH_REDRIVE_TEXT
    )
}

fn user(text: &str) -> AgentMessage {
    AgentMessage::user_input(yi_types::message::UserContent::Text(text.to_owned()), 0)
}

struct Scripted {
    responses: Mutex<Vec<AgentMessage>>,
    choices: Mutex<Vec<Option<ToolChoice>>>,
}

impl Scripted {
    fn new(responses: Vec<AgentMessage>) -> Self {
        Self {
            responses: Mutex::new(responses),
            choices: Mutex::new(Vec::new()),
        }
    }

    fn choices(&self) -> Vec<Option<ToolChoice>> {
        self.choices
            .lock()
            .map(|choices| choices.clone())
            .unwrap_or_default()
    }
}

impl yi_loop::run::StreamFn for Scripted {
    fn stream(
        &self,
        _model: &Model,
        context: &LlmContext,
        _effort: yi_types::model::Effort,
        _signal: &InterruptSignal,
    ) -> Receiver<AssistantMessageEvent> {
        if let Ok(mut choices) = self.choices.lock() {
            choices.push(context.tool_choice.clone());
        }
        let (sender, receiver) = tokio::sync::mpsc::channel(1024);
        let events = match self.responses.lock() {
            Ok(mut queue) if !queue.is_empty() => stream_with_deltas(&queue.remove(0)),
            _ => {
                let mut error = faux_assistant_message(Vec::new(), StopReason::Error);
                if let AgentMessage::Assistant { error_message, .. } = &mut error {
                    *error_message = Some("No more faux responses queued".to_owned());
                }
                vec![AssistantMessageEvent::Error {
                    reason: StopReason::Error,
                    error,
                }]
            }
        };
        for event in events {
            let _ = sender.try_send(event);
        }
        receiver
    }
}

struct EchoTool;

impl AgentTool for EchoTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "echo".to_owned(),
            description: "echoes".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            let mut result = error_tool_result(&format!("echo: {}", Value::Object(args)));
            result.usage = None;
            let _ = &mut result;
            ToolOutcome {
                result,
                is_error: false,
            }
        })
    }
}

struct BashTool;

impl AgentTool for BashTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "bash".to_owned(),
            description: "runs a program".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            ToolOutcome {
                result: error_tool_result("bash: unused"),
                is_error: false,
            }
        })
    }
}

fn kinds(events: &[AgentEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|event| match event {
            AgentEvent::AgentStart => "agent_start",
            AgentEvent::AgentEnd { .. } => "agent_end",
            AgentEvent::TurnStart => "turn_start",
            AgentEvent::TurnEnd { .. } => "turn_end",
            AgentEvent::MessageStart { .. } => "message_start",
            AgentEvent::MessageUpdate { .. } => "message_update",
            AgentEvent::MessageEnd { .. } => "message_end",
            AgentEvent::ToolExecutionStart { .. } => "tool_execution_start",
            AgentEvent::ToolExecutionUpdate { .. } => "tool_execution_update",
            AgentEvent::ToolExecutionEnd { .. } => "tool_execution_end",
            AgentEvent::PermissionRequested { .. } => "permission_requested",
            AgentEvent::PermissionResolved { .. } => "permission_resolved",
            AgentEvent::ChildUpdate { .. } => "child_update",
            AgentEvent::LandingState { .. } => "landing_state",
            AgentEvent::Wait { .. } => "wait",
            AgentEvent::Other(_) => "other",
        })
        .collect()
}

fn collector() -> (Arc<Mutex<Vec<AgentEvent>>>, impl FnMut(AgentEvent)) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (events, move |event| {
        if let Ok(mut sunk) = sink.lock() {
            sunk.push(event);
        }
    })
}

#[tokio::test]
async fn simple_text_turn_matches_pi_event_order() {
    let stream = Scripted::new(vec![faux_assistant_message(
        vec![faux_text("hello there friend")],
        StopReason::Stop,
    )]);
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    assert_eq!(
        kinds(&events),
        [
            "agent_start",
            "turn_start",
            "message_start",
            "message_end",
            "message_start",
            "message_update",
            "message_update",
            "message_update",
            "message_update",
            "message_end",
            "turn_end",
            "agent_end",
        ]
    );
    assert_eq!(collected.len(), 2);
    assert_eq!(context.messages.len(), 2);
}

#[tokio::test]
async fn tool_turn_executes_and_continues() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("marco"));
    let stream = Scripted::new(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "echo", arguments)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("polo")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let kind_list = kinds(&events);
    assert!(kind_list.contains(&"tool_execution_start"));
    assert!(kind_list.contains(&"tool_execution_end"));
    assert_eq!(
        kind_list
            .iter()
            .filter(|kind| **kind == "turn_start")
            .count(),
        2
    );
    let tool_results: Vec<_> = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::ToolResult { .. }))
        .collect();
    assert_eq!(tool_results.len(), 1);
    if let AgentMessage::ToolResult { is_error, .. } = tool_results[0] {
        assert!(!is_error);
    }
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Stop,
            ..
        })
    ));
}

#[tokio::test]
async fn a_turn_repeated_verbatim_is_steered_once_then_ended() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("again"));
    let same = || {
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments.clone())],
            StopReason::ToolUse,
        )
    };
    let stream = Scripted::new((0..10).map(|_| same()).collect());
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let breaks = collected
        .iter()
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::REPEAT_BREAK_CUSTOM_TYPE)
        })
        .count();
    assert_eq!(breaks, 1, "one steer, at the fourth identical batch");
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(
        answers,
        yi_loop::REPEAT_STOP_AT as usize,
        "the sixth identical batch ends the run"
    );

    let mut poll = Map::new();
    poll.insert("job".to_owned(), json!(1));
    let polls = Scripted::new(
        (0..8)
            .map(|_| {
                faux_assistant_message(
                    vec![faux_tool_call("p", "bash", poll.clone())],
                    StopReason::ToolUse,
                )
            })
            .chain(std::iter::once(faux_assistant_message(
                vec![faux_text("done")],
                StopReason::Stop,
            )))
            .collect(),
    );
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("wait")],
        &config,
        &signal,
        &mut emit,
        &polls,
    )
    .await;
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 9, "a job poll repeats as long as it likes");
}

async fn run_with<S: yi_loop::run::StreamFn>(stream: &S, config: &LoopConfig) -> Vec<AgentMessage> {
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let (_events, mut emit) = collector();
    let signal = InterruptSignal::default();
    run_loop(
        &mut context,
        vec![user("go")],
        config,
        &signal,
        &mut emit,
        stream,
    )
    .await
}

/// D179: `bash ls` and `todo view` taking turns never repeated the previous turn, and a
/// text-only turn had no signature, so neither loop was ever broken (audit B5, G6). The breaker
/// now counts a batch over the last six turns and fingerprints the text of a tool-less turn.
#[tokio::test]
async fn an_alternating_pair_and_a_text_only_spiral_are_broken() {
    let breaks = |collected: &[AgentMessage]| {
        collected
            .iter()
            .filter(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::REPEAT_BREAK_CUSTOM_TYPE))
            .count()
    };
    let answers = |collected: &[AgentMessage]| {
        collected
            .iter()
            .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
            .count()
    };
    let call = |word: &str| {
        let mut arguments = Map::new();
        arguments.insert("word".to_owned(), json!(word));
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments)],
            StopReason::ToolUse,
        )
    };
    let reply = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);

    let mut script: Vec<AgentMessage> = (0..4).flat_map(|_| [call("ls"), call("view")]).collect();
    script.push(reply("done"));
    let collected = run_with(&Scripted::new(script), &LoopConfig::new(faux_model())).await;
    assert_eq!(
        breaks(&collected),
        1,
        "one steer, at the third ls in five turns"
    );
    assert_eq!(answers(&collected), 9);

    let spiral = (0..10)
        .map(|n| {
            reply(if n % 2 == 0 {
                "All  green."
            } else {
                "All green.\n"
            })
        })
        .collect();
    let mut config = LoopConfig::new(faux_model());
    config.intercept_stop = Some(Box::new(|_| Some(user("keep going"))));
    let collected = run_with(&Scripted::new(spiral), &config).await;
    assert_eq!(breaks(&collected), 1, "{collected:?}");
    assert_eq!(
        answers(&collected),
        yi_loop::REPEAT_STOP_AT as usize,
        "the sixth identical reply ends the run"
    );

    let cut = || {
        faux_assistant_message(
            vec![faux_thinking(
                &"the router must rise at y=2, no, y=3, ".repeat(2_000),
            )],
            StopReason::Stop,
        )
    };
    let stream = Spiral::new(vec![cut(), cut(), cut(), cut(), reply("done")]);
    let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
    assert_eq!(breaks(&collected), 0, "a cut turn has no text to repeat");
    assert_eq!(answers(&collected), 5);
}

/// Dies with a run ended while something still stands in its way.
#[tokio::test]
async fn a_run_ends_only_once_its_finish_lets_it() {
    let done = || faux_assistant_message(vec![faux_text("Done.")], StopReason::Stop);
    let mut config = LoopConfig::new(faux_model());
    let left = Arc::new(Mutex::new(vec![user("the check failed")]));
    config.finish = Some(Box::new(move |_| {
        let left = Arc::clone(&left);
        Box::pin(async move {
            tokio::task::yield_now().await;
            left.lock().ok()?.pop()
        })
    }));
    let collected = run_with(&Scripted::new(vec![done(), done()]), &config).await;
    let replies = (collected.iter())
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(replies, 2, "{collected:?}");
}

/// D179: a prompt queued behind a running one starts its own repeat window, as it starts its
/// own cut count (D178): the same short answer to three prompts is not a spiral.
#[tokio::test]
async fn a_follow_up_prompt_starts_its_own_repeat_window() {
    let done = || faux_assistant_message(vec![faux_text("Done.")], StopReason::Stop);
    let mut config = LoopConfig::new(faux_model());
    let follow_ups = Arc::new(Mutex::new(vec![user("and this?"), user("and this?")]));
    config.get_follow_up_messages = Some(Box::new(move || {
        follow_ups
            .lock()
            .map(|mut queued| queued.pop().into_iter().collect())
            .unwrap_or_default()
    }));
    let collected = run_with(&Scripted::new(vec![done(), done(), done()]), &config).await;
    let steers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::REPEAT_BREAK_CUSTOM_TYPE))
        .count();
    assert_eq!(steers, 0, "{collected:?}");
}

/// D179 review: a fresh edit before each run of the same test is progress, yet each new edit
/// re-armed the steer, so every check from the third on was told to stop calling tools.
#[tokio::test]
async fn an_edit_then_check_loop_is_not_steered() {
    let call = |name: &str, key: &str, value: String| {
        let mut arguments = Map::new();
        arguments.insert(key.to_owned(), json!(value));
        faux_assistant_message(
            vec![faux_tool_call("c", name, arguments)],
            StopReason::ToolUse,
        )
    };
    let mut script: Vec<AgentMessage> = (0..5)
        .flat_map(|n| {
            [
                call("edit", "patch", format!("fix {n}")),
                call("bash", "command", "cargo test".to_owned()),
            ]
        })
        .collect();
    script.push(faux_assistant_message(
        vec![faux_text("fixed")],
        StopReason::Stop,
    ));
    let collected = run_with(&Scripted::new(script), &LoopConfig::new(faux_model())).await;
    let steers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::REPEAT_BREAK_CUSTOM_TYPE))
        .count();
    assert_eq!(steers, 0, "five edits, each checked once");
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Stop,
            ..
        })
    ));
}

fn three_bare_length_stops() -> Scripted {
    Scripted::new(vec![
        faux_assistant_message(vec![faux_text("thinking, thinking")], StopReason::Length),
        faux_assistant_message(vec![faux_text("still thinking")], StopReason::Length),
        faux_assistant_message(vec![faux_text("and still")], StopReason::Length),
        faux_assistant_message(vec![faux_text("never reached")], StopReason::Stop),
    ])
}

async fn drive_length_ladder(
    stream: &Scripted,
    tools: Vec<Arc<dyn AgentTool>>,
) -> (Vec<Value>, usize, Vec<AgentEvent>) {
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools,
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        stream,
    )
    .await;
    let details: Vec<Value> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                content,
                details,
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => {
                let text = match content {
                    yi_types::message::UserContent::Text(text) => text.clone(),
                    yi_types::message::UserContent::Blocks(_) => String::new(),
                };
                assert_eq!(text, yi_loop::LENGTH_REDRIVE_TEXT);
                details.clone()
            }
            _ => None,
        })
        .collect();
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    let events = events
        .lock()
        .map(|events| events.clone())
        .unwrap_or_default();
    (details, answers, events)
}

#[tokio::test]
async fn a_bare_length_stop_is_re_driven_twice_then_ends_on_the_third() {
    let stream = three_bare_length_stops();
    let (details, answers, events) =
        drive_length_ladder(&stream, vec![Arc::new(EchoTool), Arc::new(BashTool)]).await;
    assert_eq!(
        details,
        vec![
            json!({"rung": 1, "cut": false, "signal": "length_redrive"}),
            json!({"rung": 2, "cut": false, "signal": "length_redrive"})
        ]
    );
    assert_eq!(answers, 3, "the third bare length stop ends the run");
    assert_eq!(
        stream.choices(),
        vec![None, None, None],
        "no turn is forced to a tool (D163 removed the forced bash)"
    );
    assert_eq!(kinds(&events).last(), Some(&"agent_end"));
}

#[tokio::test]
async fn a_tool_call_between_length_stops_starts_the_count_over() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("x"));
    let work = || {
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments.clone())],
            StopReason::ToolUse,
        )
    };
    let spiral = || faux_assistant_message(vec![faux_text("")], StopReason::Length);
    let stream = Scripted::new(vec![
        spiral(),
        work(),
        spiral(),
        work(),
        spiral(),
        work(),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let rungs: Vec<i64> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details,
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => {
                details.as_ref().and_then(|d| d["rung"].as_i64())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        rungs,
        vec![1, 1, 1],
        "each spiral after work is a first stop"
    );
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Stop,
            ..
        })
    ));
}

/// A stream that hands every delta over in order, however many: the scripted stream's
/// try_send into a channel of 64 would drop a 60k-char thinking block on the floor.
struct Spiral {
    responses: Mutex<Vec<AgentMessage>>,
    requests: Mutex<Vec<(yi_types::model::Effort, LlmContext)>>,
}

impl Spiral {
    fn new(responses: Vec<AgentMessage>) -> Self {
        Self {
            responses: Mutex::new(responses),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// Each request's effort and context, in the order the loop sent them.
    fn requests(&self) -> Vec<(yi_types::model::Effort, LlmContext)> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }

    fn efforts(&self) -> Vec<yi_types::model::Effort> {
        self.requests()
            .into_iter()
            .map(|(effort, _)| effort)
            .collect()
    }
}

impl yi_loop::run::StreamFn for Spiral {
    fn stream(
        &self,
        _model: &Model,
        context: &LlmContext,
        effort: yi_types::model::Effort,
        _signal: &InterruptSignal,
    ) -> Receiver<AssistantMessageEvent> {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push((effort, context.clone()));
        }
        let (sender, receiver) = tokio::sync::mpsc::channel(64);
        let events = match self.responses.lock() {
            Ok(mut queue) if !queue.is_empty() => stream_with_deltas(&queue.remove(0)),
            _ => Vec::new(),
        };
        // 32-char deltas: well over 256 events sit between the cut and the `Done`, as they
        // do behind a real channel of 256 (#325).
        let events: Vec<AssistantMessageEvent> = events
            .into_iter()
            .flat_map(|event| match event {
                AssistantMessageEvent::ThinkingDelta {
                    content_index,
                    delta,
                } => delta
                    .as_bytes()
                    .chunks(32)
                    .map(|piece| AssistantMessageEvent::ThinkingDelta {
                        content_index,
                        delta: String::from_utf8_lossy(piece).into_owned(),
                    })
                    .collect::<Vec<_>>(),
                other => vec![other],
            })
            .collect();
        tokio::spawn(async move {
            for event in events {
                if sender.send(event).await.is_err() {
                    break;
                }
            }
        });
        receiver
    }
}

/// D168: a cut is not a length strike. Four consecutive cuts re-drive four times, the second
/// and later ones naming the write, and the run reaches the answer; three bare length stops
/// still end it (the test above this one).
#[tokio::test]
async fn consecutive_cuts_re_drive_past_the_third_and_name_the_write() {
    let spiral = || {
        let mut message = faux_assistant_message(
            vec![faux_thinking(
                &"the router must rise at y=2, no, y=3, ".repeat(2_000),
            )],
            StopReason::Stop,
        );
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            usage.unknown = true;
        }
        message
    };
    let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    let stream = Spiral::new(vec![spiral(), spiral(), spiral(), spiral(), answer]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 5, "four cuts and the answer: {collected:?}");
    let redrives: Vec<(u64, String)> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details: Some(details),
                content: yi_types::message::UserContent::Text(text),
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => Some((
                details
                    .get("rung")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                text.clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        redrives.iter().map(|(rung, _)| *rung).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(redrives[0].1, yi_loop::LENGTH_REDRIVE_TEXT);
    assert!(
        redrives[1..]
            .iter()
            .all(|(_, text)| text.contains("write the first version")),
        "{redrives:?}"
    );
}

/// D280: the stop guards are the config's, so an eval run's levers reach them. Four spirals and an
/// answer, run once with the cut stop at 2 and once with a cap no spiral reaches.
#[tokio::test]
async fn the_config_s_guards_decide_when_a_spiral_is_cut_and_when_it_stops() {
    let spiral = || {
        let mut message = faux_assistant_message(
            vec![faux_thinking(
                &"the router must rise at y=2, no, y=3, ".repeat(2_000),
            )],
            StopReason::Stop,
        );
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            usage.unknown = true;
        }
        message
    };
    let run = |guards: yi_loop::LoopGuards| {
        let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        let stream = Spiral::new(vec![spiral(), spiral(), spiral(), spiral(), answer]);
        async move {
            let mut context = LoopContext {
                system_prompt: String::new(),
                messages: Vec::new(),
                tools: vec![Arc::new(EchoTool)],
            };
            let mut config = LoopConfig::new(faux_model());
            config.guards = guards;
            let signal = InterruptSignal::default();
            let (_events, mut emit) = collector();
            let collected = run_loop(
                &mut context,
                vec![user("go")],
                &config,
                &signal,
                &mut emit,
                &stream,
            )
            .await;
            let answers = collected
                .iter()
                .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
                .count();
            let cuts = collected
                .iter()
                .filter(|message| {
                    matches!(message, AgentMessage::Custom { custom_type, .. }
                    if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE)
                })
                .count();
            (answers, cuts)
        }
    };
    let defaults = yi_loop::LoopGuards::default();
    assert_eq!(
        run(yi_loop::LoopGuards {
            cut_stop_at: 2,
            ..defaults
        })
        .await,
        (2, 1),
        "the second cut ends the run"
    );
    assert_eq!(
        run(yi_loop::LoopGuards {
            reasoning_cap: 200_000,
            ..defaults
        })
        .await,
        (1, 0),
        "a cap the spiral never reaches cuts nothing, and the uncut spiral is the answer"
    );
}

/// `z-ai/glm-5.3-flash` from the bundled catalog: the model and route of the 2026-09-11 sweep.
fn glm_5_3_flash() -> Option<Model> {
    yi_ai::catalog::Catalog::bundled()
        .get("openrouter", "z-ai/glm-5.3-flash")
        .cloned()
}

/// A recorded cut turn of `chars` reasoning chars (the transcript's `reasoningChars`; the text
/// itself was dropped at the cut, so filler stands in) whose last line names `label` and `last`.
fn recorded_cut(chars: usize, label: usize, last: &str) -> AgentMessage {
    let last = format!("\nwhere turn {label} stopped: {last}");
    let filler = "the bound holds at n=4, check n=5 again, ".repeat(chars / 40 + 1);
    let thinking: String = filler
        .chars()
        .take(chars.saturating_sub(last.chars().count()))
        .chain(last.chars())
        .collect();
    let mut message = faux_assistant_message(vec![faux_thinking(&thinking)], StopReason::Stop);
    if let AgentMessage::Assistant { usage, .. } = &mut message {
        usage.unknown = true;
    }
    message
}

/// The body the runtime's OpenRouter provider builds for a request, with its options.
fn openrouter_body(model: &Model, effort: yi_types::model::Effort, context: &LlmContext) -> Value {
    yi_ai::openai::build_params(
        model,
        context,
        &yi_ai::openai::OpenAiOptions {
            reasoning_effort: (effort != yi_types::model::Effort::Off).then_some(effort),
            ..yi_ai::openai::OpenAiOptions::default()
        },
    )
    .into_value()
}

fn last_message(body: &Value) -> Value {
    let mut last = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .cloned()
        .unwrap_or(Value::Null);
    let marked_text = last["content"]
        .as_array()
        .filter(|parts| parts.len() == 1 && parts[0]["cache_control"].is_object())
        .and_then(|parts| parts[0]["text"].as_str())
        .map(str::to_owned);
    if let Some(text) = marked_text {
        last["content"] = Value::String(text);
    }
    last
}

async fn run_on_glm(
    model: &Model,
    script: Vec<AgentMessage>,
    follow_up: Option<&str>,
) -> (Spiral, Vec<Value>) {
    let stream = Spiral::new(script);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let mut config = LoopConfig::new(model.clone());
    config.convert_to_llm = Box::new(yi_context::convert_to_llm);
    if let Some(text) = follow_up {
        let queued = Arc::new(Mutex::new(vec![user(text)]));
        config.get_follow_up_messages = Some(Box::new(move || {
            queued
                .lock()
                .map(|mut queued| std::mem::take(&mut *queued))
                .unwrap_or_default()
        }));
    }
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    run_loop(
        &mut context,
        vec![user("Prove the lemma in Bound.v.")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let bodies = stream
        .requests()
        .iter()
        .map(|(effort, context)| openrouter_body(model, *effort, context))
        .collect();
    (stream, bodies)
}

/// coq-block-bound on glm-5.3-flash (the 2026-09-11 sweep) was cut six times in one prompt, at
/// 48,002, 48,002, 48,001, 48,019 and 48,006 chars, and called no tool: each request grew by
/// the re-drive's words alone (11,148 to 11,380 input tokens), so each turn derived from zero.
#[tokio::test]
async fn from_the_second_cut_glm_5_3_flash_is_shown_where_its_reasoning_stopped() {
    let recorded = [48_002, 48_002, 48_001, 48_019, 48_006, 48_006];
    let script = recorded
        .iter()
        .enumerate()
        .map(|(index, chars)| {
            recorded_cut(
                *chars,
                index + 1,
                "the upper bound still needs its induction",
            )
        })
        .collect();
    let model = glm_5_3_flash().expect("the bundled catalog carries glm-5.3-flash");
    let (_stream, bodies) = run_on_glm(&model, script, None).await;
    assert_eq!(
        bodies.len(),
        6,
        "the sixth cut ends the run, as it ended coq-block-bound"
    );
    for body in &bodies {
        assert_eq!(
            body["reasoning"],
            json!({"effort": "low"}),
            "the route refuses none"
        );
        assert!(body.get("tool_choice").is_none(), "{body}");
    }
    assert_eq!(
        last_message(&bodies[1]),
        json!({"role": "user", "content": fenced_redrive()}),
        "a first cut is re-driven as before"
    );
    for (cut, body) in bodies.iter().enumerate().skip(2) {
        let text = last_message(body)["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            text.contains(&format!("where turn {cut} stopped")),
            "the request after cut {cut} ends: {text}"
        );
        let body = text
            .strip_prefix("<yi_internal_context source=\"length_redrive\">\n")
            .unwrap_or_default();
        assert!(body.starts_with(yi_loop::CUT_REDRIVE_TEXT), "{text}");
        assert!(text.chars().count() < 10_000, "a quote, not the cut");
    }
}

fn re_drive(request: &LlmContext) -> Option<String> {
    let fence = "<yi_internal_context source=\"length_redrive\">\n";
    request
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            AgentMessage::User {
                content: UserContent::Text(text),
                ..
            } => text
                .strip_prefix(fence)?
                .strip_suffix("</yi_internal_context>")?
                .strip_suffix('\n')
                .map(str::to_owned),
            _ => None,
        })
}

/// Incident: a second cut's 8,000 quoted chars rode every later request after a reply answered it.
#[tokio::test]
async fn a_read_re_drive_quotes_nothing_while_an_unread_one_quotes_its_tail() {
    let script = vec![
        recorded_cut(48_002, 1, "«l'induzione» still owes a step"),
        recorded_cut(48_002, 2, "«l'induzione» still owes a step"),
        faux_assistant_message(
            vec![faux_tool_call("c-1", "echo", Map::new())],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ];
    let model = glm_5_3_flash().expect("the bundled catalog carries glm-5.3-flash");
    let (stream, _bodies) = run_on_glm(&model, script, None).await;
    let requests = stream.requests();
    assert_eq!(requests.len(), 4, "two cuts, a tool call and the answer");
    let unread = re_drive(&requests[2].1).expect("the second cut is re-driven with a quote");
    assert!(
        unread.contains("<cut_reasoning>") && unread.contains("«l'induzione»"),
        "an unread re-drive is sent whole: {unread}"
    );
    assert!(
        re_drive(&requests[3].1).is_none(),
        "a reply answered the quote, so the spent re-drive rides no request"
    );
    assert!(
        requests[3]
            .1
            .messages
            .iter()
            .any(|message| matches!(message, AgentMessage::Assistant { .. })),
        "the reply that read the quote is intact"
    );
}

/// A prompt queued behind a spiral runs in the same loop (ACP `session/prompt` while busy):
/// it goes out as the first prompt went out, and its first cut is re-driven as a first cut.
#[tokio::test]
async fn a_follow_up_after_three_cuts_sends_what_the_first_prompt_sent() {
    let answer = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
    let script = vec![
        recorded_cut(48_002, 1, "the upper bound still needs its induction"),
        recorded_cut(48_002, 2, "the upper bound still needs its induction"),
        recorded_cut(48_001, 3, "the upper bound still needs its induction"),
        answer("first"),
        recorded_cut(48_019, 4, "the upper bound still needs its induction"),
        answer("second"),
    ];
    let model = glm_5_3_flash().expect("the bundled catalog carries glm-5.3-flash");
    let (stream, bodies) = run_on_glm(&model, script, Some("and then?")).await;
    let efforts = stream.efforts();
    assert_eq!(bodies.len(), 6, "{efforts:?}");
    let configured = model.clamp_effort(yi_types::model::Effort::default());
    assert!(
        efforts.iter().all(|effort| *effort == configured),
        "every request at the configured effort: {efforts:?}"
    );
    assert_eq!(bodies[4]["reasoning"], bodies[0]["reasoning"]);
    assert_eq!(
        last_message(&bodies[4]),
        json!({"role": "user", "content": "and then?"})
    );
    assert_eq!(
        last_message(&bodies[5]),
        json!({"role": "user", "content": fenced_redrive()}),
        "the follow-up's first cut quotes nothing"
    );
}

/// D178: the audit slice's photonic trials were cut 22 times, never more than four in a row,
/// because a tool call between cuts started the count over, so twelve was never approached.
/// The sixth cut of a prompt ends the run, calls or not.
#[tokio::test]
async fn cut_turns_are_counted_per_prompt_not_per_tool_call() {
    let spiral = || {
        faux_assistant_message(
            vec![faux_thinking(
                &"the router must rise at y=2, no, y=3, ".repeat(2_000),
            )],
            StopReason::Stop,
        )
    };
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("x"));
    let work = || {
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments.clone())],
            StopReason::ToolUse,
        )
    };
    let mut script: Vec<AgentMessage> = (0..6).flat_map(|_| [spiral(), work()]).collect();
    script.push(faux_assistant_message(
        vec![faux_text("never reached")],
        StopReason::Stop,
    ));
    let stream = Spiral::new(script);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let rungs: Vec<i64> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details,
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => {
                details.as_ref().and_then(|d| d["rung"].as_i64())
            }
            _ => None,
        })
        .collect();
    assert_eq!(rungs, vec![1, 2, 3, 4, 5], "a tool call keeps the count");
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 11, "the sixth cut ends the run: {collected:?}");
}

/// D178: a prompt queued behind a running one (ACP `session/prompt` while busy) arrives as a
/// follow-up in the same loop; it starts its own cut count, not the fifth cut of the last one.
#[tokio::test]
async fn a_follow_up_prompt_starts_its_own_cut_count() {
    let spiral = || {
        faux_assistant_message(
            vec![faux_thinking(
                &"the router must rise at y=2, no, y=3, ".repeat(2_000),
            )],
            StopReason::Stop,
        )
    };
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("x"));
    let work = || {
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments.clone())],
            StopReason::ToolUse,
        )
    };
    let answer = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
    let mut script: Vec<AgentMessage> = (0..5).flat_map(|_| [spiral(), work()]).collect();
    script.extend([answer("first"), spiral(), answer("second")]);
    let stream = Spiral::new(script);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let mut config = LoopConfig::new(faux_model());
    let follow_ups = Arc::new(Mutex::new(vec![user("and then?")]));
    config.get_follow_up_messages = Some(Box::new(move || {
        follow_ups
            .lock()
            .map(|mut queued| std::mem::take(&mut *queued))
            .unwrap_or_default()
    }));
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let rungs: Vec<i64> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details,
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => {
                details.as_ref().and_then(|d| d["rung"].as_i64())
            }
            _ => None,
        })
        .collect();
    assert_eq!(rungs, vec![1, 2, 3, 4, 5, 1], "{collected:?}");
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 13, "the follow-up reaches its answer");
}

/// D163 amended: the provider settles a cut turn from the generation record and its `Done`
/// carries the measured usage; the cut message keeps it instead of the chars/4 estimate.
#[tokio::test]
async fn a_cut_turn_keeps_the_usage_the_provider_settled() {
    let mut spiral = faux_assistant_message(
        vec![faux_thinking(
            &"the router must rise at y=2, no, y=3, ".repeat(2_000),
        )],
        StopReason::Stop,
    );
    if let AgentMessage::Assistant { usage, .. } = &mut spiral {
        usage.input = 7_642;
        usage.output = 12_000;
        usage.reasoning = Some(12_000);
        usage.cost.total = serde_json::Number::from_f64(0.0035).unwrap();
        usage.unknown = false;
    }
    let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    let stream = Spiral::new(vec![spiral, answer]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let cut = collected
        .iter()
        .find(|message| matches!(message, AgentMessage::Assistant { .. }))
        .expect("the cut turn is kept");
    if let AgentMessage::Assistant {
        content,
        stop_reason,
        usage,
        ..
    } = cut
    {
        assert_eq!(*stop_reason, StopReason::Length);
        assert!(content.is_empty(), "{content:?}");
        assert_eq!(
            (usage.input, usage.output, usage.reasoning),
            (7_642, 12_000, Some(12_000))
        );
        assert_eq!(usage.cost.total.as_f64(), Some(0.0035));
        assert!(!usage.unknown, "{usage:?}");
    }
}

/// Row 0023's photonic attempts reasoned to the 32k cap with no tool call; the loop now cuts
/// the request at the reasoning budget, keeps a bare length stop with no thinking block, and
/// re-drives.
#[tokio::test]
async fn a_reasoning_spiral_is_cut_at_the_char_budget_and_re_driven() {
    let mut spiral = faux_assistant_message(
        vec![faux_thinking(
            &"the router must rise at y=2, no, y=3, ".repeat(2_000),
        )],
        StopReason::Stop,
    );
    // a stream that closes with no usage chunk: the estimate stands, marked unknown
    if let AgentMessage::Assistant { usage, .. } = &mut spiral {
        usage.unknown = true;
    }
    let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    let stream = Spiral::new(vec![spiral, answer]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let answers: Vec<&AgentMessage> = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .collect();
    assert_eq!(answers.len(), 2, "{collected:?}");
    if let AgentMessage::Assistant {
        content,
        stop_reason,
        usage,
        ..
    } = answers[0]
    {
        assert_eq!(*stop_reason, StopReason::Length);
        assert!(
            content.is_empty(),
            "the runaway thinking is not kept: {content:?}"
        );
        assert!(usage.reasoning.unwrap_or(0) >= 12_000, "{usage:?}");
        assert!(
            usage.unknown,
            "an estimate is never a measurement: {usage:?}"
        );
    }
    let redrive = collected
        .iter()
        .find_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details,
                ..
            } if custom_type == yi_loop::LENGTH_REDRIVE_CUSTOM_TYPE => details.clone(),
            _ => None,
        })
        .expect("one re-drive");
    assert_eq!(redrive["rung"], 1);
    assert_eq!(redrive["cut"], true);
    assert!(redrive["reasoningChars"].as_u64().unwrap_or(0) >= yi_loop::REASONING_CHAR_CAP as u64);
}

#[tokio::test]
async fn length_stop_fails_every_tool_call() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("truncated"));
    let stream = Scripted::new(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "echo", arguments)],
            StopReason::Length,
        ),
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let error_result = collected.iter().find_map(|message| match message {
        AgentMessage::ToolResult {
            is_error, content, ..
        } => Some((is_error, content)),
        _ => None,
    });
    let (is_error, content) = error_result.expect("tool result present");
    assert!(is_error);
    if let yi_types::message::Content::Text { text, .. } = &content[0] {
        assert!(text.contains("output token limit"));
    }
    assert!(kinds(&events).contains(&"tool_execution_end"));
}

/// D178: a call too long for the output ceiling is re-issued whole and truncated again, its
/// partial arguments different each time, so neither the repeat breaker nor a reset length
/// count ended it; each truncated call is a length strike and the third ends the run.
#[tokio::test]
async fn a_length_stop_carrying_a_truncated_call_is_a_strike() {
    let truncated = |n: usize| {
        let mut arguments = Map::new();
        arguments.insert("content".to_owned(), json!("x".repeat(n)));
        faux_assistant_message(
            vec![faux_tool_call("w", "echo", arguments)],
            StopReason::Length,
        )
    };
    let stream = Scripted::new(vec![
        truncated(1),
        truncated(2),
        truncated(3),
        faux_assistant_message(vec![faux_text("never reached")], StopReason::Stop),
    ]);
    let (_details, answers, events) = drive_length_ladder(&stream, vec![Arc::new(EchoTool)]).await;
    assert_eq!(answers, 3, "the third truncated call ends the run");
    assert_eq!(kinds(&events).last(), Some(&"agent_end"));
}

fn dropped_stream() -> AgentMessage {
    let mut error = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant {
        error_message,
        usage,
        ..
    } = &mut error
    {
        *error_message = Some("boom (upstream Wafer)".to_owned());
        usage.reasoning = Some(9163);
    }
    error
}

/// Dies with a quota 429 classed as transport: the exhausted window got a second request and a steer.
#[tokio::test]
async fn an_exhausted_quota_is_not_retried() {
    let mut quota = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut quota {
        *error_message = Some("HTTP 429 quota exhausted: {\"error\":{}}".to_owned());
    }
    let stream = Scripted::new(vec![
        quota,
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
    assert!(
        !collected.iter().any(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE)),
        "a refused quota is final"
    );
}

/// Incident: a past-cap `retry-after` 429 and a refusal that billed output both read as a dropped
/// stream, so the loop sent the request again with a steer saying nothing reached the transcript.
#[tokio::test]
async fn a_provider_verdict_is_final_however_much_it_cost() {
    for text in [
        "HTTP 429 retry refused: the provider asked to wait 61s, past the 60s retry cap: {}",
        "The model refused: I can't help with that.",
    ] {
        let mut verdict = faux_assistant_message(Vec::new(), StopReason::Error);
        if let AgentMessage::Assistant {
            error_message,
            usage,
            ..
        } = &mut verdict
        {
            *error_message = Some(text.to_owned());
            usage.output = 12;
        }
        let stream = Scripted::new(vec![
            verdict,
            faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
        ]);
        let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
        let answers = collected
            .iter()
            .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
            .count();
        assert_eq!(answers, 1, "one request for {text}: {collected:?}");
    }
}

/// Incident: a 400 was classed transport http, so the loop sent it again with the 99-byte
/// "the same turn runs again" steer; a 400 refuses the same bytes however many times it is sent.
#[tokio::test]
async fn a_400_body_ends_the_turn_with_no_retry_and_no_steer() {
    let mut refused = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut refused {
        *error_message = Some(
            "HTTP 400: {\"error\":{\"message\":\"Invalid schema for function 'done'\",\"type\":\"invalid_request_error\"}}"
                .to_owned(),
        );
    }
    let stream = Scripted::new(vec![
        refused,
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
    assert!(
        !collected.iter().any(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE)),
        "a 400 is final: {collected:?}"
    );
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 1, "one request, not a second: {collected:?}");
}

/// Dies with a read timeout that delivered nothing ending the run: the driver saw a crash, not a resume.
#[tokio::test]
async fn a_read_timeout_that_showed_nothing_continues_the_run() {
    let mut timeout = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut timeout {
        *error_message = Some("Network Error: timed out reading response".to_owned());
    }
    let stream = Scripted::new(vec![
        timeout,
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Stop,
            ..
        })
    ));
}

/// Dies with a spent read deadline re-run as a dropped stream: the silent gateway then costs a
/// second full deadline, and the refusal says "not retried".
#[tokio::test]
async fn a_spent_read_deadline_ends_the_run_without_a_second_wait() {
    let mut timeout = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut timeout {
        *error_message = Some("timed out reading response after 60 s (the model's readTimeoutSecs, default 60); raise readTimeoutSecs on the model in the catalog entry; 1 attempt ran, not retried".to_owned());
    }
    let stream = Scripted::new(vec![
        timeout,
        faux_assistant_message(vec![faux_text("second wait")], StopReason::Stop),
    ]);
    let collected = run_with(&stream, &LoopConfig::new(faux_model())).await;
    assert!(
        matches!(
            collected.last(),
            Some(AgentMessage::Assistant {
                stop_reason: StopReason::Error,
                ..
            })
        ),
        "{collected:?}"
    );
    assert_eq!(stream.choices().len(), 1, "the turn ran again");
}

#[tokio::test]
async fn a_dropped_stream_that_showed_nothing_is_retried_once() {
    let stream = Scripted::new(vec![
        dropped_stream(),
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let retries = collected
        .iter()
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, details, .. }
                if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE
                && details.as_ref().and_then(|d| d["error"].as_str()) == Some("boom (upstream Wafer)"))
        })
        .count();
    assert_eq!(
        retries, 1,
        "the dropped stream rides once as a hidden retry"
    );
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Stop,
            ..
        })
    ));

    let twice = Scripted::new(vec![dropped_stream(), dropped_stream()]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &twice,
    )
    .await;
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(answers, 2, "a second dropped stream ends the run");

    let synthetic = Scripted::new(vec![faux_assistant_message(Vec::new(), StopReason::Error)]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &synthetic,
    )
    .await;
    assert!(
        !collected.iter().any(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE)),
        "an error with zero usage never reached a provider and is not retried"
    );

    let mut wire = faux_assistant_message(Vec::new(), StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut wire {
        *error_message = Some("Error while decoding chunks".to_owned());
    }
    let cut = Scripted::new(vec![
        wire,
        faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &cut,
    )
    .await;
    assert!(
        collected.iter().any(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE)),
        "a wire failure with zero usage is a dropped stream and is retried"
    );
}

/// OpenRouter's in-band error chunk as the mapper leaves it: thinking shown, no usage, the
/// raw stop marked; the text is the 2026-09-09 night's Wafer 502.
fn in_band_error() -> AgentMessage {
    let mut error = faux_assistant_message(vec![faux_thinking("hmm")], StopReason::Error);
    if let AgentMessage::Assistant {
        error_message,
        raw_stop_reason,
        usage,
        ..
    } = &mut error
    {
        *error_message =
            Some("Internal Server Error (upstream Wafer, code 502, server_error)".to_owned());
        *raw_stop_reason = Some(yi_types::message::RAW_STOP_IN_BAND_ERROR.to_owned());
        *usage = yi_types::message::Usage::unknown();
    }
    error
}

/// Runs the script against the echo tool: the hidden stream retries that rode it, and the
/// stop reason the run ended on.
async fn run_script(script: Vec<AgentMessage>) -> (usize, Option<StopReason>) {
    let stream = Scripted::new(script);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &InterruptSignal::default(),
        &mut emit,
        &stream,
    )
    .await;
    let retries = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::STREAM_RETRY_CUSTOM_TYPE))
        .count();
    let last = match collected.last() {
        Some(AgentMessage::Assistant { stop_reason, .. }) => Some(stop_reason.clone()),
        _ => None,
    };
    (retries, last)
}

#[tokio::test]
async fn an_in_band_provider_error_is_retried_once() {
    let recovered = || faux_assistant_message(vec![faux_text("recovered")], StopReason::Stop);
    assert_eq!(
        run_script(vec![in_band_error(), recovered()]).await,
        (1, Some(StopReason::Stop)),
        "an in-band error that showed nothing runs again"
    );
    assert_eq!(
        run_script(vec![in_band_error(), in_band_error()]).await,
        (1, Some(StopReason::Error)),
        "a second in a row ends the run"
    );
    let tool_turn = faux_assistant_message(
        vec![faux_tool_call("call-1", "echo", Map::new())],
        StopReason::ToolUse,
    );
    assert_eq!(
        run_script(vec![
            in_band_error(),
            tool_turn,
            in_band_error(),
            recovered()
        ])
        .await,
        (2, Some(StopReason::Stop)),
        "a clean turn between two errors gives the second its own retry"
    );
}

#[tokio::test]
async fn error_stop_ends_turn_without_tools() {
    let mut error = faux_assistant_message(vec![faux_text("half an answer")], StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut error {
        *error_message = Some("boom".to_owned());
    }
    let stream = Scripted::new(vec![error]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let kind_list = kinds(&events);
    assert_eq!(kind_list.last(), Some(&"agent_end"));
    assert!(!kind_list.contains(&"tool_execution_start"));
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Error,
            ..
        })
    ));
}

#[tokio::test]
async fn follow_up_messages_restart_the_loop() {
    let stream = Scripted::new(vec![
        faux_assistant_message(vec![faux_text("first")], StopReason::Stop),
        faux_assistant_message(vec![faux_text("second")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let mut config = LoopConfig::new(faux_model());
    let follow_ups = Arc::new(Mutex::new(vec![user("and then?")]));
    let queue = Arc::clone(&follow_ups);
    config.get_follow_up_messages = Some(Box::new(move || {
        queue
            .lock()
            .map(|mut queued| std::mem::take(&mut *queued))
            .unwrap_or_default()
    }));
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let assistant_count = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(assistant_count, 2);
    assert_eq!(
        kinds(&events)
            .iter()
            .filter(|kind| **kind == "turn_start")
            .count(),
        2
    );
    let _ = zero_usage();
    let _ = ExecutionMode::Parallel;
}

#[tokio::test]
async fn a_misspelled_tool_name_is_repaired_once() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("marco"));
    let stream = Scripted::new(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "functions.Echo_tool", arguments)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let _ = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let results: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::ToolResult { content, .. },
            } => Some(
                content
                    .iter()
                    .map(|block| match block {
                        yi_types::message::Content::Text { text, .. } => text.clone(),
                        _ => String::new(),
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert!(
        results.iter().any(|text| text.contains("echo: ")),
        "{results:?}"
    );
    assert!(
        !results.iter().any(|text| text.contains("not found")),
        "{results:?}"
    );
}

#[tokio::test]
async fn an_unrepairable_tool_name_still_fails() {
    let stream = Scripted::new(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "teleport", Map::new())],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let _ = run_loop(
        &mut context,
        vec![user("hi")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    assert!(
        events.iter().any(|event| matches!(
            event,
            AgentEvent::MessageEnd {
                message: AgentMessage::ToolResult { content, .. }
            } if content.iter().any(|block| matches!(
                block,
                yi_types::message::Content::Text { text, .. } if text.contains("Tool teleport not found")
            ))
        )),
        "an unknown tool must still fail with its own name"
    );
}

/// A stream still in flight: it emits a delta, fires the interrupt the way a
/// user pressing Esc does, then goes quiet with the channel still open — which
/// is what an uncancelled provider stream looks like from the loop's side.
struct Trickle {
    signal: Arc<InterruptSignal>,
}

impl yi_loop::run::StreamFn for Trickle {
    fn stream(
        &self,
        _model: &Model,
        _context: &LlmContext,
        _effort: yi_types::model::Effort,
        _signal: &InterruptSignal,
    ) -> Receiver<AssistantMessageEvent> {
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        let signal = Arc::clone(&self.signal);
        tokio::spawn(async move {
            let partial =
                |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
            let _ = sender
                .send(AssistantMessageEvent::Start {
                    partial: partial(""),
                })
                .await;
            let _ = sender
                .send(AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: "one ".to_owned(),
                })
                .await;
            signal.fire();
            // The sender stays open and silent: nothing cancels a provider
            // stream, so after the interrupt the HTTP body is still hanging and
            // no further event is ever going to arrive. The turn has to end on
            // the signal alone or it does not end at all.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            drop(sender);
        });
        receiver
    }
}

#[tokio::test]
async fn an_interrupt_mid_stream_ends_the_turn_instead_of_riding_it_out() {
    let signal = Arc::new(InterruptSignal::default());
    let stream = Trickle {
        signal: Arc::clone(&signal),
    };
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let config = LoopConfig::new(faux_model());
    let (events, mut emit) = collector();
    let collected = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        run_loop(
            &mut context,
            vec![user("stream something long")],
            &config,
            &signal,
            &mut emit,
            &stream,
        ),
    )
    .await
    .expect("a fired interrupt must end the turn; without a checkpoint in the stream consumer the loop waits on a stream that will never speak again");

    let reasons: Vec<StopReason> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Assistant { stop_reason, .. } => Some(stop_reason.clone()),
            _ => None,
        })
        .collect();
    assert!(
        reasons.contains(&StopReason::Aborted),
        "a fired interrupt must end the turn as aborted, not error or run to \
         completion: {reasons:?}"
    );
    // The turn is over: nothing kept streaming past the interrupt.
    let ends = events
        .lock()
        .map(|events| {
            events
                .iter()
                .filter(|event| matches!(event, AgentEvent::AgentEnd { .. }))
                .count()
        })
        .unwrap_or_default();
    assert_eq!(ends, 1, "the turn ends exactly once");
}

/// A tool that sleeps, and reports Parallel or Sequential mode.
struct SleepTool {
    name: &'static str,
    mode: ExecutionMode,
    delay_ms: u64,
}

impl AgentTool for SleepTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: self.name.to_owned(),
            description: "sleeps".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execution_mode(&self, _args: &Map<String, Value>) -> ExecutionMode {
        self.mode
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        let delay = self.delay_ms;
        Box::pin(async move {
            // The shipped path is `ToolAdapter`'s `spawn_blocking`, so the
            // sleep blocks a pool thread rather than yielding: an overlap here
            // is the overlap a real read-kind batch gets.
            let _ = tokio::task::spawn_blocking(move || {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            })
            .await;
            ToolOutcome {
                result: error_tool_result("slept"),
                is_error: false,
            }
        })
    }
}

/// P4: a batch of parallel-mode (read-kind) calls overlaps — the wall clock
/// comes in under half the summed per-call durations, which scales with load
/// where a fixed millisecond bound does not — and results keep call order.
#[tokio::test]
async fn parallel_read_batch_overlaps_and_stamps_duration() {
    let calls: Vec<yi_types::message::Content> = (0..4)
        .map(|i| faux_tool_call(&format!("call-{i}"), "sleeper", Map::new()))
        .collect();
    let stream = Scripted::new(vec![
        faux_assistant_message(calls, StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(SleepTool {
            name: "sleeper",
            mode: ExecutionMode::Parallel,
            delay_ms: 80,
        })],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let started = std::time::Instant::now();
    let _ = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let elapsed = started.elapsed().as_millis();
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let mut end_order = Vec::new();
    let mut summed = 0_u128;
    for event in events.iter() {
        if let AgentEvent::ToolExecutionEnd {
            tool_call_id,
            result,
            ..
        } = event
        {
            end_order.push(tool_call_id.clone());
            let stamped = result
                .details
                .get("durationMs")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default();
            assert!(stamped > 0, "durationMs stamped: {result:?}");
            summed += u128::from(stamped);
        }
    }
    assert!(
        elapsed * 2 < summed,
        "batch was serial: {elapsed}ms wall against {summed}ms summed"
    );
    assert_eq!(end_order, ["call-0", "call-1", "call-2", "call-3"]);
}

/// A sequential-mode (mutating) call in the middle splits the batch: the
/// writes never overlap with anything.
#[tokio::test]
async fn sequential_tool_splits_the_batch() {
    let calls = vec![
        faux_tool_call("call-a", "sleeper", Map::new()),
        faux_tool_call("call-b", "writer", Map::new()),
        faux_tool_call("call-c", "sleeper", Map::new()),
    ];
    let stream = Scripted::new(vec![
        faux_assistant_message(calls, StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![
            Arc::new(SleepTool {
                name: "sleeper",
                mode: ExecutionMode::Parallel,
                delay_ms: 40,
            }),
            Arc::new(SleepTool {
                name: "writer",
                mode: ExecutionMode::Sequential,
                delay_ms: 40,
            }),
        ],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let started = std::time::Instant::now();
    let _ = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    // Three serial 40ms stretches (each single-item batch) stay ordered; a
    // lower bound only tightens under load, so it cannot flake high.
    assert!(started.elapsed() >= std::time::Duration::from_millis(110));
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let ends: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolExecutionEnd { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ends, ["call-a", "call-b", "call-c"]);
}

/// Markup the mapper could not read as a call is not an answer either: the turn ends as an
/// error the surface can show, not as prose that says `<tool_call>`.
#[tokio::test]
async fn unparsed_call_markup_ends_the_turn_as_an_error() -> Result<(), Box<dyn std::error::Error>>
{
    let stream = Scripted::new(vec![faux_assistant_message(
        vec![faux_text(
            "<tool_call>read<arg_key>path</arg_key><arg_value>a.rs",
        )],
        StopReason::Stop,
    )]);
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("read it")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let last = collected.last();
    let Some(AgentMessage::Assistant {
        stop_reason,
        error_message,
        ..
    }) = last
    else {
        return Err(format!("the turn ends on the assistant message: {last:?}").into());
    };
    assert_eq!(*stop_reason, StopReason::Error);
    assert_eq!(
        error_message.as_deref(),
        Some(yi_loop::run::UNPARSED_MARKUP)
    );
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    assert!(
        !kinds(&events).contains(&"tool_execution_start"),
        "nothing ran: {:?}",
        kinds(&events)
    );
    Ok(())
}

/// A kernel cell the host saw block in a family wait (`rlm.wait`, `rlm.request`), or not.
struct Cell {
    waits: Arc<std::sync::atomic::AtomicU64>,
    blocks: bool,
}

impl AgentTool for Cell {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "ipython".to_owned(),
            description: "runs a cell".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            if self.blocks {
                self.waits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            ToolOutcome {
                result: error_tool_result("cell ran"),
                is_error: false,
            }
        })
    }
}

/// The repeat breaks and assistant turns of eight identical calls to `tool` then an answer,
/// under a host whose wait count moves only when a cell blocks.
async fn repeated(tool: &str, code: &str, blocks: bool) -> (usize, usize) {
    let mut arguments = Map::new();
    arguments.insert("code".to_owned(), json!(code));
    let mut script: Vec<_> = (0..8)
        .map(|_| {
            faux_assistant_message(
                vec![faux_tool_call("c", tool, arguments.clone())],
                StopReason::ToolUse,
            )
        })
        .collect();
    script.push(faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    ));
    let waits = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![
            Arc::new(EchoTool),
            Arc::new(Cell {
                waits: Arc::clone(&waits),
                blocks,
            }),
        ],
    };
    let mut config = LoopConfig::new(faux_model());
    config.waiting = Some(Arc::new(move || {
        waits.load(std::sync::atomic::Ordering::SeqCst)
    }));
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &InterruptSignal::default(),
        &mut emit,
        &Scripted::new(script),
    )
    .await;
    let breaks = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == yi_loop::REPEAT_BREAK_CUSTOM_TYPE))
        .count();
    let answers = collected
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    (breaks, answers)
}

/// Incident: a parent waiting on its children sent the same wait cell each turn, the breaker
/// told it nothing was changing, and its session ended with the children in it. Dies with the
/// breaker reading the cell's text: `print(await rlm.status())` beside the wait read as work.
#[tokio::test]
async fn a_cell_the_host_saw_wait_is_never_a_repeat() {
    let code = "print(await rlm.status())\nr = await rlm.wait(30)\nprint(r['changed'])";
    assert_eq!(
        repeated("ipython", code, true).await,
        (0, 9),
        "every wait ran and the run ended on its own answer"
    );
}

/// Dies with the exemption read off the cell's text: a wait-shaped cell the host never saw
/// block is a repeat, and a repeated call beside live work is steered as before.
#[tokio::test]
async fn a_batch_the_host_saw_no_wait_in_is_a_repeat_whatever_it_says() {
    let (breaks, _) = repeated("ipython", "r = await rlm.wait(300)\nprint(r)", false).await;
    assert_eq!(breaks, 1, "the text of a cell is not a wait");
    let (breaks, _) = repeated("echo", "make check", false).await;
    assert_eq!(
        breaks, 1,
        "a repeat that is not a wait is steered as before"
    );
}

/// A mutating tool whose run is interrupted: it fires the signal, as Esc does mid-call.
struct Stopper;

impl AgentTool for Stopper {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "stopper".to_owned(),
            description: "is interrupted while it runs".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execution_mode(&self, _args: &Map<String, Value>) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            signal.fire();
            ToolOutcome {
                result: error_tool_result("stopper: interrupted"),
                is_error: true,
            }
        })
    }
}

/// Incident: an interrupt during the first of three sequential calls left two calls with no
/// result on disk, and the loop then sent one more billed request before settling as aborted.
#[tokio::test]
async fn an_interrupt_answers_every_call_and_sends_no_request()
-> Result<(), Box<dyn std::error::Error>> {
    let calls = (0..3)
        .map(|index| faux_tool_call(&format!("call-{index}"), "stopper", Map::new()))
        .collect();
    let stream = Scripted::new(vec![
        faux_assistant_message(calls, StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("never requested")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(Stopper)],
    };
    let compactions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&compactions);
    let mut config = LoopConfig::new(faux_model());
    config.maybe_compact = Some(Box::new(
        move |_: &[AgentMessage], _: &yi_types::model::Model, _| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { None })
        },
    ));
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let answered: Vec<&str> = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::ToolResult { tool_call_id, .. } => Some(tool_call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        answered,
        ["call-0", "call-1", "call-2"],
        "every call has a result"
    );
    let ends = events
        .lock()
        .map_err(|error| error.to_string())?
        .iter()
        .filter(|event| matches!(event, AgentEvent::ToolExecutionEnd { .. }))
        .count();
    assert_eq!(ends, 3, "the host sees every call end");
    assert_eq!(stream.choices().len(), 1, "no request after the interrupt");
    assert_eq!(
        compactions.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "no summarizer request after the interrupt"
    );
    assert!(matches!(
        collected.last(),
        Some(AgentMessage::Assistant {
            stop_reason: StopReason::Aborted,
            ..
        })
    ));
    Ok(())
}

struct Retried;

impl yi_loop::run::StreamFn for Retried {
    fn stream(
        &self,
        _model: &Model,
        _context: &LlmContext,
        _effort: yi_types::model::Effort,
        _signal: &InterruptSignal,
    ) -> Receiver<AssistantMessageEvent> {
        let (sender, receiver) = tokio::sync::mpsc::channel(64);
        let mut events = stream_with_deltas(&faux_assistant_message(
            vec![faux_text("ok")],
            StopReason::Stop,
        ));
        events.insert(
            1,
            AssistantMessageEvent::Waiting {
                wait: yi_types::event::Wait::Retry {
                    attempt: 1,
                    of: 3,
                    delay_ms: 500,
                    cause: "HTTP 429".to_owned(),
                },
            },
        );
        for event in events {
            let _ = sender.try_send(event);
        }
        receiver
    }
}

/// Dies with the retry folded into the message as a silent delta: nothing told a surface the
/// turn was waiting out a provider's backoff.
#[tokio::test]
async fn a_provider_retry_reaches_the_surfaces_as_a_wait() {
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let (events, mut emit) = collector();
    run_loop(
        &mut context,
        vec![user("hi")],
        &LoopConfig::new(faux_model()),
        &InterruptSignal::default(),
        &mut emit,
        &Retried,
    )
    .await;
    let events = events.lock().unwrap_or_else(|error| error.into_inner());
    let waits: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Wait { wait } => Some(wait.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        waits,
        vec![Some(yi_types::event::Wait::Retry {
            attempt: 1,
            of: 3,
            delay_ms: 500,
            cause: "HTTP 429".to_owned(),
        })]
    );
}

/// A retry that really waits: its backoff announced, 400 ms spent, then the reply.
struct Backoff;

impl yi_loop::run::StreamFn for Backoff {
    fn stream(
        &self,
        _model: &Model,
        _context: &LlmContext,
        _effort: yi_types::model::Effort,
        _signal: &InterruptSignal,
    ) -> Receiver<AssistantMessageEvent> {
        let (sender, receiver) = tokio::sync::mpsc::channel(64);
        let events = stream_with_deltas(&faux_assistant_message(
            vec![faux_text("ok")],
            StopReason::Stop,
        ));
        tokio::spawn(async move {
            let wait = yi_types::event::Wait::Retry {
                attempt: 1,
                of: 3,
                delay_ms: 400,
                cause: "HTTP 429".to_owned(),
            };
            let _ = sender.send(AssistantMessageEvent::Waiting { wait }).await;
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            for event in events {
                let _ = sender.send(event).await;
            }
        });
        receiver
    }
}

/// A request's recorded `elapsed_ms` runs from the attempt that was answered, not from before a
/// retry's backoff (#873): the cache fold subtracts it from the reply's end to find the start a
/// TTL runs from, so a backoff counted in it would stretch the gap before the request.
#[tokio::test]
async fn a_retry_backoff_is_not_counted_in_the_requests_elapsed_time() {
    let mut context = LoopContext {
        system_prompt: "sys".to_owned(),
        messages: Vec::new(),
        tools: Vec::new(),
    };
    let (_events, mut emit) = collector();
    run_loop(
        &mut context,
        vec![user("hi")],
        &LoopConfig::new(faux_model()),
        &InterruptSignal::default(),
        &mut emit,
        &Backoff,
    )
    .await;
    let elapsed = context.messages.iter().find_map(|message| match message {
        AgentMessage::Assistant { diagnostics, .. } => diagnostics
            .iter()
            .flatten()
            .find(|note| note.diagnostic_type == "cache")?
            .details
            .as_ref()?
            .get("elapsed_ms")?
            .as_u64(),
        _ => None,
    });
    assert!(elapsed.is_some_and(|elapsed| elapsed < 200), "{elapsed:?}");
}

/// The `agent_end` reason a surface reads instead of rebuilding it from the last stop.
async fn ended_with(stream: &Scripted, config: &LoopConfig) -> Option<RunEnd> {
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(EchoTool)],
    };
    let (events, mut emit) = collector();
    run_loop(
        &mut context,
        vec![user("go")],
        config,
        &InterruptSignal::default(),
        &mut emit,
        stream,
    )
    .await;
    let events = events
        .lock()
        .map(|events| events.clone())
        .unwrap_or_default();
    events.iter().find_map(|event| match event {
        AgentEvent::AgentEnd { reason, .. } => Some(reason.clone()),
        _ => None,
    })?
}

#[tokio::test]
async fn every_end_carries_its_own_reason() {
    let mut arguments = Map::new();
    arguments.insert("word".to_owned(), json!("x"));
    let batch = || {
        faux_assistant_message(
            vec![faux_tool_call("c", "echo", arguments.clone())],
            StopReason::ToolUse,
        )
    };
    let calls: Vec<AgentMessage> = (0..8).map(|_| batch()).collect();
    let mut error = faux_assistant_message(vec![faux_text("half")], StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut error {
        *error_message = Some("boom".to_owned());
    }
    let cases: Vec<(&str, Vec<AgentMessage>, RunEnd)> = vec![
        (
            "stop",
            vec![faux_assistant_message(
                vec![faux_text("done")],
                StopReason::Stop,
            )],
            RunEnd::Stop,
        ),
        ("error", vec![error], RunEnd::Error),
        (
            "aborted",
            vec![faux_assistant_message(Vec::new(), StopReason::Aborted)],
            RunEnd::Aborted,
        ),
        ("guard", calls, RunEnd::Guard),
        (
            "length",
            vec![
                faux_assistant_message(vec![faux_text("a")], StopReason::Length),
                faux_assistant_message(vec![faux_text("b")], StopReason::Length),
                faux_assistant_message(vec![faux_text("c")], StopReason::Length),
            ],
            RunEnd::Length,
        ),
    ];
    for (what, script, expected) in cases {
        let ended = ended_with(&Scripted::new(script), &LoopConfig::new(faux_model())).await;
        assert_eq!(ended, Some(expected), "{what}");
    }
    let mut config = LoopConfig::new(faux_model());
    config.should_stop_after_turn = Some(Box::new(|_| true));
    let quiet = Scripted::new(vec![
        faux_assistant_message(vec![faux_text("first")], StopReason::Stop),
        faux_assistant_message(vec![faux_text("second")], StopReason::Stop),
    ]);
    assert_eq!(ended_with(&quiet, &config).await, Some(RunEnd::Drained));
}

/// A sequential tool whose arguments name its outcome: `fail` is an error, `exit` a non-zero exit
/// with no error flag (a bash run that ran and fell short). `gates` false is a read or ledger
/// call, whose failure leaves the rest of its message running.
struct Step {
    name: &'static str,
    gates: bool,
    ran: Arc<Mutex<Vec<String>>>,
}

impl AgentTool for Step {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: self.name.to_owned(),
            description: "a step".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn execution_mode(&self, _args: &Map<String, Value>) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn gates_message(&self, _args: &Map<String, Value>) -> bool {
        self.gates
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            if let Ok(mut ran) = self.ran.lock() {
                ran.push(tool_call_id.to_owned());
            }
            let mut result = error_tool_result("step ran");
            if let Some(code) = args.get("exit")
                && let Value::Object(details) = &mut result.details
            {
                details.insert("exitCode".to_owned(), code.clone());
            }
            ToolOutcome {
                result,
                is_error: args.get("fail") == Some(&json!(true)),
            }
        })
    }
}

type Outcomes = Vec<(String, bool, Option<String>, String)>;

/// One assistant message carrying `calls`, then a closing text; every result as (id, is_error,
/// errorKind, text) in order.
async fn one_message(
    calls: Vec<(&str, &str, Value)>,
    tools: Vec<Arc<dyn AgentTool>>,
) -> Result<Outcomes, Box<dyn std::error::Error>> {
    let blocks = calls
        .into_iter()
        .map(|(id, name, args)| {
            let Value::Object(args) = args else {
                return Err("arguments must be an object");
            };
            Ok(faux_tool_call(id, name, args))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let stream = Scripted::new(vec![
        faux_assistant_message(blocks, StopReason::ToolUse),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools,
    };
    let config = LoopConfig::new(faux_model());
    let (_events, mut emit) = collector();
    let collected = run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &InterruptSignal::default(),
        &mut emit,
        &stream,
    )
    .await;
    let outcomes = collected
        .iter()
        .filter_map(|message| match message {
            AgentMessage::ToolResult {
                tool_call_id,
                is_error,
                details,
                content,
                ..
            } => Some((
                tool_call_id.clone(),
                *is_error,
                details
                    .as_ref()
                    .and_then(|d| d.get("errorKind"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                content
                    .iter()
                    .filter_map(|block| match block {
                        yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>(),
            )),
            _ => None,
        })
        .collect();
    Ok(outcomes)
}

/// The guard, exhaustively over three writes or commands that each pass or fail: exactly the
/// calls up to and including the first failure run, and every later one is answered `not_run`
/// naming the call that stopped it, so a test queued behind a refused edit never reports.
#[tokio::test]
async fn a_message_stops_at_its_first_failed_write_or_command()
-> Result<(), Box<dyn std::error::Error>> {
    for mask in 0_u8..8 {
        let ran = Arc::new(Mutex::new(Vec::new()));
        let tool = Arc::new(Step {
            name: "edit",
            gates: true,
            ran: Arc::clone(&ran),
        });
        let ids = ["c0", "c1", "c2"];
        let calls = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, "edit", json!({"fail": mask & (1 << i) != 0})))
            .collect();
        let outcomes = one_message(calls, vec![tool]).await?;
        let first = (0..3).find(|i| mask & (1 << i) != 0);
        let expected_ran: Vec<String> = ids
            .iter()
            .take(first.map_or(3, |i| i + 1))
            .map(|id| (*id).to_owned())
            .collect();
        let ran = ran.lock().map_err(|_| "poisoned")?.clone();
        assert_eq!(ran, expected_ran, "pattern {mask:03b}");
        assert_eq!(outcomes.len(), 3, "every call is answered once");
        for (id, is_error, kind, text) in outcomes.iter().skip(expected_ran.len()) {
            let failed = first
                .and_then(|i| ids.get(i))
                .ok_or("a skip needs a failure")?;
            assert!(*is_error, "{id}");
            assert_eq!(kind.as_deref(), Some("not_run"), "{id}");
            assert!(
                text.contains(&format!("({failed}) failed earlier in this message")),
                "{text}"
            );
        }
    }
    Ok(())
}

/// A command that ran and exited non-zero stops its message though `is_error` is false; a failed
/// read or ledger call does not.
#[tokio::test]
async fn a_nonzero_exit_stops_the_message_and_a_failed_read_does_not()
-> Result<(), Box<dyn std::error::Error>> {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let bash = Arc::new(Step {
        name: "bash",
        gates: true,
        ran: Arc::clone(&ran),
    });
    let outcomes = one_message(
        vec![
            ("b0", "bash", json!({"exit": 101})),
            ("b1", "bash", json!({})),
        ],
        vec![bash],
    )
    .await?;
    assert_eq!(ran.lock().map_err(|_| "poisoned")?.as_slice(), ["b0"]);
    assert_eq!(
        outcomes.get(1).and_then(|o| o.2.as_deref()),
        Some("not_run")
    );

    let ran = Arc::new(Mutex::new(Vec::new()));
    let todo = Arc::new(Step {
        name: "todo",
        gates: false,
        ran: Arc::clone(&ran),
    });
    let edit = Arc::new(Step {
        name: "edit",
        gates: true,
        ran: Arc::clone(&ran),
    });
    one_message(
        vec![
            ("t0", "todo", json!({"fail": true})),
            ("e0", "edit", json!({})),
        ],
        vec![todo, edit],
    )
    .await?;
    assert_eq!(ran.lock().map_err(|_| "poisoned")?.as_slice(), ["t0", "e0"]);
    Ok(())
}

/// A read-kind call by its execution mode; `looks` is what still runs after a failure.
struct Look {
    name: &'static str,
    looks: bool,
}

impl AgentTool for Look {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: self.name.to_owned(),
            description: "a look".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn runs_after_failure(&self, _args: &Map<String, Value>) -> bool {
        self.looks
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            ToolOutcome {
                result: error_tool_result("looked"),
                is_error: false,
            }
        })
    }
}

fn step_and_looks() -> Vec<Arc<dyn AgentTool>> {
    let look = |name, looks| -> Arc<dyn AgentTool> { Arc::new(Look { name, looks }) };
    let bash = Step {
        name: "bash",
        gates: true,
        ran: Arc::default(),
    };
    vec![Arc::new(bash), look("read", true), look("answer", false)]
}

/// Dies with a read answered "not executed" because an edit before it failed, or with the answer
/// and the test beside it running over work that did not happen.
#[tokio::test]
async fn a_read_still_runs_after_a_failed_write_and_an_answer_does_not()
-> Result<(), Box<dyn std::error::Error>> {
    let outcomes = one_message(
        vec![
            ("b0", "bash", json!({"fail": true})),
            ("r0", "read", json!({})),
            ("a0", "answer", json!({})),
            ("r1", "read", json!({})),
            ("b1", "bash", json!({})),
        ],
        step_and_looks(),
    )
    .await?;
    let kinds: Vec<_> = (outcomes.iter())
        .map(|(id, _, kind, _)| (id.as_str(), kind.as_deref()))
        .collect();
    let expected = [
        ("b0", None),
        ("r0", None),
        ("a0", Some("not_run")),
        ("r1", None),
        ("b1", Some("not_run")),
    ];
    assert_eq!(kinds, expected);
    Ok(())
}

/// Dies with a message of five hundred calls running: 64 run whole, 65 run none and the first
/// result says how many were sent, the cap and what to send instead.
#[tokio::test]
async fn a_message_over_the_call_cap_runs_nothing_and_says_so()
-> Result<(), Box<dyn std::error::Error>> {
    for (sent, runs) in [(64_usize, true), (65, false)] {
        let ids: Vec<String> = (0..sent).map(|n| format!("r{n}")).collect();
        let calls = ids.iter().map(|id| (id.as_str(), "read", json!({})));
        let outcomes = one_message(calls.collect(), step_and_looks()).await?;
        assert_eq!(outcomes.len(), sent, "every call is answered once");
        for (id, _, kind, _) in &outcomes {
            assert_eq!(kind.is_none(), runs, "{sent}: {id}");
        }
        let first = outcomes.first().map_or("", |outcome| outcome.3.as_str());
        let notice =
            "[0 of 65 calls ran: one message carries at most MESSAGE_CALLS (64); send at most 64";
        assert_eq!(first.starts_with(notice), !runs, "{first}");
    }
    Ok(())
}

/// After an interrupt every unrun call is still answered `aborted` (D245), never `not_run`.
#[tokio::test]
async fn an_interrupt_still_answers_aborted() -> Result<(), Box<dyn std::error::Error>> {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let edit = Arc::new(Step {
        name: "edit",
        gates: true,
        ran: Arc::clone(&ran),
    });
    let outcomes = one_message(
        vec![("s0", "stopper", json!({})), ("e0", "edit", json!({}))],
        vec![Arc::new(Stopper), edit],
    )
    .await?;
    assert!(ran.lock().map_err(|_| "poisoned")?.is_empty());
    assert_eq!(
        outcomes.get(1).and_then(|o| o.2.as_deref()),
        Some("aborted")
    );
    Ok(())
}

struct StrictTool;

impl AgentTool for StrictTool {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: "strict".to_owned(),
            description: "runs only under a write plan".to_owned(),
            parameters: json!({"type": "object"}),
            freeform: None,
        }
    }

    fn validate(&self, args: &Map<String, Value>) -> Result<(), String> {
        if args.get("plan").and_then(Value::as_str) == Some("write") {
            return Ok(());
        }
        Err("strict needs plan=\"write\"".to_owned())
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            ToolOutcome {
                result: error_tool_result("strict ran"),
                is_error: false,
            }
        })
    }
}

fn tool_results(context: &LoopContext) -> Vec<String> {
    context
        .messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::ToolResult { content, .. } => {
                Some(yi_types::message::join_text(content, "\n"))
            }
            _ => None,
        })
        .collect()
}

/// Incident: one refused call in a message of eight still ran the other seven, and each of them
/// answered "failed earlier in this message", which cost eight calls to learn one validation error.
#[tokio::test]
async fn a_message_is_refused_whole_when_one_call_cannot_run() {
    let mut good = Map::new();
    good.insert("plan".to_owned(), json!("write"));
    let mut bad = Map::new();
    bad.insert("plan".to_owned(), json!("read"));
    let stream = Scripted::new(vec![
        faux_assistant_message(
            vec![
                faux_tool_call("call-1", "strict", good.clone()),
                faux_tool_call("call-2", "strict", bad),
                faux_tool_call("call-3", "strict", good),
            ],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut context = LoopContext {
        system_prompt: String::new(),
        messages: Vec::new(),
        tools: vec![Arc::new(StrictTool)],
    };
    let config = LoopConfig::new(faux_model());
    let signal = InterruptSignal::default();
    let (events, mut emit) = collector();
    run_loop(
        &mut context,
        vec![user("go")],
        &config,
        &signal,
        &mut emit,
        &stream,
    )
    .await;
    let _ = events;
    let results = tool_results(&context);
    assert_eq!(results.len(), 3, "{results:?}");
    let (Some(first), Some(second), Some(third)) =
        (results.first(), results.get(1), results.get(2))
    else {
        return;
    };
    assert!(
        second.contains("strict needs plan=\"write\"") && !second.contains("admitted whole"),
        "{second}"
    );
    for sibling in [first, third] {
        assert!(sibling.contains("admitted whole"), "{sibling}");
        assert!(
            !sibling.contains("strict ran"),
            "a refused message must not run its valid calls: {sibling}"
        );
    }
}
