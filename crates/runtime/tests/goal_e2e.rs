use crate::RED_PYTEST;
use crate::own::own;
use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Number, json};
use yi_ai::anthropic::Mapper;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_ai::openai::ChunkMapper;
use yi_ai::sse::SseDecoder;

use crate::faux_model::faux_model;
use yi_loop::ExecutionMode;
use yi_runtime::goal::{
    GOAL_EXISTS_ERROR, GoalService, StoreHandle, attach_goal, budget_limit_text, continuation_text,
    objective_updated_text, record_discovery, released_text,
};
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::goal::{Goal, GoalStatus};
use yi_types::message::{AgentMessage, Cost, StopReason, Usage, UserContent};
use yi_types::schedule::DeliveryMode;
use yi_types::subagent::Discovery;

type TestResult = Result<(), Box<dyn Error>>;

fn memory_store() -> yi_session::SharedSession {
    Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: "goal-test".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )))
}

type Service = (
    Arc<GoalService>,
    yi_session::SharedSession,
    Arc<Mutex<Vec<AgentMessage>>>,
);

fn service_with_plans() -> std::io::Result<(Scratch, Service)> {
    let root = Scratch::new("yi-goal-plans")?;
    let store = memory_store();
    let handle = store.clone();
    let delivered: Arc<Mutex<Vec<AgentMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&delivered);
    let service = Arc::new(
        GoalService::new(
            Arc::new(move || Some(handle.clone())),
            Arc::new(move |message, _mode: DeliveryMode| {
                if let Ok(mut queue) = sink.lock() {
                    queue.push(message);
                }
            }),
            root.to_path_buf(),
        )
        .with_plans_dir(root.join("plans")),
    );
    Ok((root, (service, store, delivered)))
}

fn goal_with(objective: &str) -> Goal {
    Goal {
        objective: objective.to_owned(),
        status: GoalStatus::Active,
        token_budget: Some(1000),
        tokens_used: 250,
        time_used_seconds: 60,
        created: 0,
        updated: 0,
        check: None,
        check_timeout_ms: None,
        check_failure: None,
        discoveries: Vec::new(),
        by_client: false,
        extra: serde_json::Map::new(),
    }
}

#[test]
fn every_goal_prompt_fills_every_placeholder() {
    let hostile = "ship «porté» 完成 {{ token_budget }} {{ check_status }} {{ plan_frontier }}";
    for objective in ["finish the port", hostile] {
        let goal = goal_with(objective);
        for text in [
            continuation_text(&goal, None),
            budget_limit_text(&goal),
            objective_updated_text(&goal),
            released_text(&goal, 3),
        ] {
            let quoted = format!("<untrusted_objective>\n{objective}\n</untrusted_objective>");
            assert!(text.contains(&quoted), "{text}");
            let rest = text.replacen(objective, "", 1);
            assert!(!rest.contains("{{") && !rest.contains("}}"), "{text}");
        }
        for text in [
            continuation_text(&goal, None),
            budget_limit_text(&goal),
            objective_updated_text(&goal),
        ] {
            assert!(text.contains("Tokens used: 250") && text.contains("Token budget: 1000"));
        }
    }
}

#[test]
fn create_fails_while_unfinished_and_survives_the_store_fact() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("ship phase 6", Some(1000), None, None)?;
    let error = service
        .create("another", None, None, None)
        .err()
        .ok_or("must fail")?;
    assert_eq!(error, GOAL_EXISTS_ERROR);
    service.update("complete")?;
    service.create("next objective", None, None, None)?;
    let stored = yi_session::lock_session(&store)
        .goal()
        .ok_or("goal fact must persist in the store")?;
    assert_eq!(stored.objective, "next objective");
    assert_eq!(stored.status, GoalStatus::Active);
    Ok(())
}

#[test]
fn budget_crossing_limits_the_goal_and_delivers_one_reminder() -> TestResult {
    let (_plans, (service, store, delivered)) = service_with_plans()?;
    service.create("bounded work", Some(100), None, None)?;
    let zero = || Number::from(0u64);
    let usage = Usage {
        input: 80,
        output: 40,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens: 120,
        cost: Cost {
            input: zero(),
            output: zero(),
            cache_read: zero(),
            cache_write: zero(),
            total: zero(),
        },
        unknown: false,
    };
    let with_usage = AgentMessage::Assistant {
        content: vec![faux_text("work")],
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        model: "faux-1".to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage,
        stop_reason: StopReason::Stop,
        raw_stop_reason: None,
        end_turn: None,
        deferred: None,
        error_message: None,
        timestamp: 0,
    };
    service.observe(&yi_types::event::AgentEvent::MessageEnd {
        message: with_usage.clone(),
    });
    let goal = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(goal.tokens_used, 120, "input + output");
    assert_eq!(
        goal.status,
        GoalStatus::BudgetLimited,
        "crossing the budget must limit the goal"
    );
    service.observe(&yi_types::event::AgentEvent::MessageEnd {
        message: with_usage,
    });
    let reminders = delivered
        .lock()
        .map_err(|error| error.to_string())?
        .iter()
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == "goal_prompt")
        })
        .count();
    assert_eq!(
        reminders, 1,
        "the budget reminder is one-shot on the Active->BudgetLimited transition"
    );
    Ok(())
}

/// Anthropic's documented Messages stream order, with a 9,000-token cached prefix.
const CACHED_REPLY: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_01XFDUDYJgAACzvnptvVoYEL","type":"message","role":"assistant","content":[],"model":"claude-opus-4-5","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":500,"cache_creation_input_tokens":0,"cache_read_input_tokens":9000,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: ping
data: {"type":"ping"}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Checked."}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":300}}

event: message_stop
data: {"type":"message_stop"}

"#;

fn mapped(sse: &str) -> Result<AgentMessage, Box<dyn Error>> {
    let mut mapper = Mapper::new(&faux_model(128_000));
    let mut decoder = SseDecoder::default();
    let mut events = decoder.feed(sse);
    events.extend(decoder.finish());
    for event in events {
        mapper.push(&serde_json::from_str(&event.data)?);
    }
    match mapper.finish() {
        yi_types::event::AssistantMessageEvent::Done { message, .. } => Ok(message),
        other => Err(format!("the stream did not finish: {other:?}").into()),
    }
}

fn goal_after(
    service: &GoalService,
    store: &yi_session::SharedSession,
    reply: &AgentMessage,
) -> Result<Goal, Box<dyn Error>> {
    service.observe(&yi_types::event::AgentEvent::MessageEnd {
        message: reply.clone(),
    });
    Ok(yi_session::lock_session(store).goal().ok_or("goal")?)
}

#[test]
fn a_cached_reply_costs_the_goal_its_fresh_tokens_and_not_its_cache_reads() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("cached work", Some(1000), None, None)?;
    let reply = mapped(CACHED_REPLY)?;
    let AgentMessage::Assistant { usage, .. } = &reply else {
        return Err("not an assistant message".into());
    };
    assert_eq!(
        (usage.input, usage.cache_read, usage.output),
        (500, 9000, 300)
    );
    assert_eq!(usage.context(), 9500, "the request held the cached prefix");
    let first = goal_after(&service, &store, &reply)?;
    assert_eq!(first.tokens_used, 800, "input 500 + output 300");
    assert_eq!(first.status, GoalStatus::Active);
    let second = goal_after(&service, &store, &reply)?;
    assert_eq!(second.tokens_used, 1600);
    assert_eq!(second.status, GoalStatus::BudgetLimited);
    Ok(())
}

/// The OpenAI mapper takes the cache counts off `prompt_tokens`, so a low prompt maps negative.
#[test]
fn a_prompt_count_below_its_cache_counts_still_costs_the_goal_its_reply() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("odd gateway", Some(1000), None, None)?;
    let mut mapper = ChunkMapper::new(&faux_model(128_000));
    let _ = mapper.push_chunk(&json!({
        "id": "chatcmpl-1",
        "choices": [{"delta": {"content": "Checked."}, "finish_reason": "stop"}],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 30,
            "prompt_tokens_details": {"cached_tokens": 300, "cache_write_tokens": 25}
        }
    }));
    let Some(yi_types::event::AssistantMessageEvent::Done { message: reply, .. }) =
        mapper.finish().pop()
    else {
        return Err("the chunk did not finish".into());
    };
    let AgentMessage::Assistant { usage, .. } = &reply else {
        return Err("not an assistant message".into());
    };
    assert_eq!(usage.input, -225, "the mapper emits a negative input");
    let used = goal_after(&service, &store, &reply)?.tokens_used;
    assert_eq!(
        used, 55,
        "cache writes 25 + output 30; the negative input takes nothing"
    );
    Ok(())
}

#[tokio::test]
async fn active_goal_continues_past_idle_until_a_failing_turn_blocks_it() -> TestResult {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("first turn")],
        StopReason::Stop,
    )]);
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("second turn")],
        StopReason::Stop,
    )]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    let store = memory_store();
    session.attach_store(store.clone())?;
    let service = attach_goal(
        &session,
        std::env::temp_dir().join(".yi/plans"),
        std::env::temp_dir(),
    );
    service.create("keep going until proven done", None, None, None)?;

    session.prompt("start")?;
    let mut blocked = false;
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        let status = yi_session::lock_session(&store)
            .goal()
            .map(|goal| goal.status);
        if status == Some(GoalStatus::Blocked) {
            blocked = true;
            break;
        }
    }
    assert!(
        blocked,
        "an exhausted faux provider errors the turn and the error must block the goal"
    );
    let continuations = session
        .messages()
        .iter()
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, content: UserContent::Text(text), .. }
                if custom_type == "goal_prompt" && text.contains("Continue working toward the active thread goal"))
        })
        .count();
    assert!(
        continuations >= 2,
        "each idle with an Active goal must re-inject the continuation prompt: {continuations}"
    );
    Ok(())
}

#[test]
fn three_idle_continuations_reach_the_next_request_as_one_newest_copy() -> TestResult {
    let (_plans, (service, _store, delivered)) = service_with_plans()?;
    service.create("ship the port «完成»", None, None, None)?;
    let reply = || faux_assistant_message(vec![faux_text("still working")], StopReason::Stop);
    let mut record = vec![AgentMessage::user_input(
        UserContent::Text("start".to_owned()),
        0,
    )];
    let mut requests = vec![yi_context::convert_to_llm(&record)];
    for _ in 0..3 {
        service.observe(&yi_types::event::AgentEvent::AgentStart);
        service.observe(&yi_types::event::AgentEvent::AgentEnd {
            messages: vec![],
            reason: None,
        });
        let continuation = delivered
            .lock()
            .map_err(|error| error.to_string())?
            .pop()
            .ok_or("an idle AgentEnd under an Active goal delivers a continuation")?;
        record.push(reply());
        record.push(continuation);
        requests.push(yi_context::convert_to_llm(&record));
    }
    let sent = |request: &[AgentMessage]| {
        request
            .iter()
            .filter(|message| yi_context::internal_source(message) == Some("goal"))
            .count()
    };
    assert_eq!(
        sent(requests.last().ok_or("a request")?),
        1,
        "the fourth request carries exactly one goal continuation"
    );
    let newest = requests
        .last()
        .ok_or("a request")?
        .iter()
        .find(|message| yi_context::internal_source(message) == Some("goal"))
        .ok_or("the newest continuation")?;
    let AgentMessage::User {
        content: UserContent::Text(text),
        ..
    } = newest
    else {
        return Err("the continuation is fenced user text".into());
    };
    assert!(
        text.contains("ship the port «完成»"),
        "the newest copy is the active goal's: {text}"
    );
    let bytes = |request: &Vec<AgentMessage>| serde_json::to_vec(request).map(|body| body.len());
    let growth: Vec<usize> = requests
        .windows(2)
        .map(|pair| Ok(bytes(&pair[1])? - bytes(&pair[0])?))
        .collect::<Result<Vec<usize>, serde_json::Error>>()?;
    assert!(
        growth[0] >= growth[2] + 4_000,
        "an idle AgentEnd after the second continuation grows a request by at most its reply: \
         {growth:?}"
    );
    Ok(())
}

#[test]
fn a_session_with_one_continuation_sends_its_copy_unchanged() -> TestResult {
    let (_plans, (service, store, delivered)) = service_with_plans()?;
    service.create("finish the port", None, None, None)?;
    service.observe(&yi_types::event::AgentEvent::AgentStart);
    service.observe(&yi_types::event::AgentEvent::AgentEnd {
        messages: vec![],
        reason: None,
    });
    let AgentMessage::Custom {
        content: UserContent::Text(text),
        timestamp,
        ..
    } = delivered
        .lock()
        .map_err(|error| error.to_string())?
        .pop()
        .ok_or("a continuation")?
    else {
        return Err("the continuation is a custom text message".into());
    };
    let record = vec![
        AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
        faux_assistant_message(vec![faux_text("working")], StopReason::Stop),
        AgentMessage::host_note("goal_prompt", text.clone(), timestamp),
    ];
    let sent = yi_context::convert_to_llm(&record);
    assert_eq!(
        sent.last(),
        Some(&yi_context::wrap_internal("goal", &text, timestamp)),
        "one continuation is sent as it was written"
    );
    assert!(yi_session::lock_session(&store).goal().is_some());
    Ok(())
}

#[test]
fn placeholders_in_check_output_and_plan_labels_stay_literal() -> TestResult {
    use yi_types::plan::doc::{GoalText, Plan, PlanId, PlanTier, Todo, TodoLabel};
    let label = "port «A» {{ objective }} 完成";
    let failure = "unit «A» missing {{ objective }} {{ plan_frontier }}";
    let plan = Plan::opening(
        PlanId::new("braces")?,
        GoalText::new("keep braces")?,
        PlanTier::Root,
        vec![Todo::pending(TodoLabel::new(label)?)],
    );
    let mut goal = goal_with("finish the port");
    goal.check_failure = Some(failure.to_owned());
    let text = continuation_text(&goal, Some(&plan));
    assert!(text.contains(failure), "{text}");
    assert!(text.contains(&format!("- {label}")), "{text}");
    Ok(())
}

#[test]
fn continuation_prompt_interpolates_budgets() -> TestResult {
    let goal = goal_with("finish the port");
    let text = continuation_text(&goal, None);
    assert!(text.contains("<untrusted_objective>\nfinish the port\n</untrusted_objective>"));
    assert!(text.contains("Tokens remaining: 750"));
    assert!(
        text.contains("goal.update"),
        "the prompt must name Yi's tool surface"
    );
    assert!(
        !text.contains("update_plan"),
        "the update_plan paragraph is adapted out (D26)"
    );
    Ok(())
}

#[test]
fn check_gate_rejects_completion_and_persists_the_evidence() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create(
        "provably done work",
        None,
        Some("echo unit A missing; exit 3".to_owned()),
        None,
    )?;
    let error = service.update("complete").err().ok_or("must reject")?;
    assert!(
        error.contains("completion rejected") && error.contains("exited 3"),
        "rejection must carry the exit evidence: {error}"
    );
    assert!(
        error.contains("unit A missing"),
        "tail must survive: {error}"
    );
    let stored = yi_session::lock_session(&store)
        .goal()
        .ok_or("goal fact must persist")?;
    assert_eq!(
        stored.status,
        GoalStatus::Active,
        "a rejected claim stays active"
    );
    let failure = stored
        .check_failure
        .ok_or("audit must persist on rejection")?;
    assert!(failure.contains("unit A missing"));
    let text = continuation_text(
        &yi_session::lock_session(&store).goal().ok_or("goal")?,
        None,
    );
    assert!(
        text.contains("rejected by the goal check") && text.contains("unit A missing"),
        "continuation must carry the failure: {text}"
    );
    Ok(())
}

/// #906 review: a check is model-written and its red tail goes back to the model, so a key it
/// inherited from yi was printed there.
#[test]
fn a_red_check_prints_no_provider_key() -> TestResult {
    // SAFETY: nextest runs each test in a process of its own, so no thread reads the env.
    unsafe { std::env::set_var("OPENAI_API_KEY", "ENV-906-OPENAI") };
    let (_plans, (service, _store, _delivered)) = service_with_plans()?;
    let check = "printenv OPENAI_API_KEY; echo checked; false";
    service.create("leak", None, Some(check.to_owned()), None)?;
    let error = service.update("complete").err().ok_or("must reject")?;
    assert!(
        error.contains("checked") && !error.contains("ENV-906"),
        "{error}"
    );
    Ok(())
}

/// The refusal of a check run in a scratch directory that lives as long as the first value.
fn refusal_in(check: &str) -> Result<(Scratch, String), Box<dyn Error>> {
    let (root, (service, _store, _delivered)) = service_with_plans()?;
    service.create("check output", None, Some(check.to_owned()), None)?;
    Ok((root, service.update("complete").err().ok_or("must reject")?))
}

fn refusal_of(check: &str) -> Result<String, Box<dyn Error>> {
    Ok(refusal_in(check)?.1)
}

#[test]
fn a_declared_check_that_cannot_start_is_refused_not_run() -> TestResult {
    let error = refusal_of("jsut check")?;
    assert!(
        error.contains("`jsut` is not runnable (exit 127"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_red_check_keeps_its_verdict_and_names_the_cut() -> TestResult {
    let error = refusal_of(&format!("cat '{RED_PYTEST}'; exit 1"))?;
    for verdict in [
        "FAILED test_ledger.py::test_case_217 - AssertionError: ledger total drifted",
        "1 failed, 399 passed",
        "collected 400 items",
    ] {
        assert!(error.contains(verdict), "{verdict}: {error}");
    }
    assert!(
        error.contains("bytes kept (VIEW_CEILING 16384); the rest: bash ("),
        "{error}"
    );
    let total = std::fs::metadata(RED_PYTEST)?.len();
    let capture = format!("kept 30000 of {total} bytes (OUTPUT_CAP 30000 per stream)");
    assert!(
        error.contains(&capture),
        "the capture's own cut is named too: {error}"
    );
    assert!(
        error.len() < yi_tools::VIEW_CEILING + 1024,
        "{}",
        error.len()
    );
    Ok(())
}

/// Runs the call a cut row names, from a scratch directory that is not where the check ran.
fn rerun_log(refusal: &str) -> Result<(Option<i32>, Vec<u8>), Box<dyn Error>> {
    let (_, rest) = refusal.split_once("the rest: bash ").ok_or(refusal)?;
    let (call, _) = rest.split_once(" > view.log 2>&1").ok_or(rest)?;
    let dir = Scratch::new("yi-goal-rerun")?;
    let script = format!("{call} > view.log 2>&1");
    let mut bash = yi_tools::command("bash");
    bash.args(["-c", &script]).current_dir(&*dir);
    let never: yi_tools::CancelFlag = Arc::new(|| false);
    let rerun = yi_tools::run_captured(bash, None, &never, yi_tools::OUTPUT_CAP)?;
    Ok((rerun.exit_code, std::fs::read(dir.join("view.log"))?))
}

#[test]
fn the_rerun_a_cut_row_names_writes_the_full_output_to_its_file() -> TestResult {
    let (_root, refusal) = refusal_in(&format!("cat '{RED_PYTEST}'; exit 1"))?;
    let (code, log) = rerun_log(&refusal)?;
    assert_eq!(code, Some(1), "the check's own exit survives the rerun");
    assert_eq!(log, std::fs::read(RED_PYTEST)?);
    Ok(())
}

/// Dies with the row naming the command alone: a check that ran in a child's lane or a
/// `cwd_subdir` reran in the reader's tree, where a relative path finds nothing or another file.
#[test]
fn a_relative_check_reruns_where_it_ran_not_where_it_is_read() -> TestResult {
    let (root, (service, _store, _delivered)) = service_with_plans()?;
    std::fs::write(
        root.join("noisy.sh"),
        format!("cat '{RED_PYTEST}'; exit 1\n"),
    )?;
    service.create("relative", None, Some("sh ./noisy.sh".to_owned()), None)?;
    let refusal = service.update("complete").err().ok_or("must reject")?;
    let (code, log) = rerun_log(&refusal)?;
    assert_eq!(code, Some(1), "{refusal:.300}");
    assert_eq!(log, std::fs::read(RED_PYTEST)?);
    Ok(())
}

/// Dies with the stored failure being the whole view: it is printed again by every continuation.
#[test]
fn a_later_copy_of_a_long_failure_keeps_its_verdict_and_names_the_cut() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    let check = format!("cat '{RED_PYTEST}'; exit 1");
    service.create("long failure", None, Some(check), None)?;
    let refusal = service.update("complete").err().ok_or("must reject")?;
    assert!(
        refusal.contains("collected 400 items"),
        "the first copy is whole"
    );
    let goal = yi_session::lock_session(&store).goal().ok_or("goal")?;
    let text = continuation_text(&goal, None);
    for shown in [
        "1 failed, 399 passed",
        "bytes kept (REPEAT_BYTES 2000); the rest: the refusal that first carried this output",
        "goal check `cat '",
    ] {
        assert!(text.contains(shown), "{shown}: {text:.600}");
    }
    assert!(!text.contains("collected 400 items"), "{text:.600}");
    let stored = goal.check_failure.as_deref().unwrap_or_default();
    assert!(
        stored.len() < 2_600 && refusal.len() > 16_000,
        "{}",
        stored.len()
    );
    Ok(())
}

#[test]
fn a_checks_output_is_whole_at_the_ceiling_and_cut_one_byte_past_it() -> TestResult {
    let ceiling = yi_tools::VIEW_CEILING;
    let printing = |bytes: usize| format!("head -c {bytes} /dev/zero | tr '\\0' x; exit 1");
    let at = refusal_of(&printing(ceiling))?;
    assert!(at.contains(&"x".repeat(ceiling)) && !at.contains("VIEW_CEILING"));
    let past = refusal_of(&printing(ceiling + 1))?;
    assert!(
        past.contains("of 16385 bytes kept (VIEW_CEILING 16384)"),
        "{past}"
    );
    assert!(!past.contains(&"x".repeat(ceiling + 1)));
    Ok(())
}

#[test]
fn check_gate_passes_and_clears_the_failure() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("done when true", None, Some("false".to_owned()), None)?;
    assert!(service.update("complete").is_err());
    let store_goal = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert!(store_goal.check_failure.is_some());
    // The check itself changed state (here: the command), so the same claim now verifies.
    let mut goal = store_goal;
    goal.check = Some("true".to_owned());
    yi_session::lock_session(&store).set_goal(goal)?;
    service.update("complete")?;
    let stored = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(stored.status, GoalStatus::Complete);
    assert!(
        stored.check_failure.is_none(),
        "a verified claim clears the audit"
    );
    Ok(())
}

#[test]
fn check_gate_timeout_rejects_with_the_timeout_named() -> TestResult {
    let (_plans, (service, _store, _delivered)) = service_with_plans()?;
    service.create("slow check", None, Some("sleep 5".to_owned()), Some(100))?;
    let error = service.update("complete").err().ok_or("must time out")?;
    assert!(
        error.contains("timed out after 100 ms"),
        "timeout must be named: {error}"
    );
    Ok(())
}

fn seed_plan(root: &std::path::Path, check: &str) -> TestResult {
    seed_plan_of(root, "t1", check)
}

/// The canonical plan file is truth: one Active root whose single todo carries
/// the runnable acceptance a discovery row can name.
fn seed_plan_of(root: &std::path::Path, label: &str, check: &str) -> TestResult {
    use yi_types::plan::doc::{
        Check, Delegation, GoalText, Plan, PlanId, PlanTier, SpawnSpec, Todo, TodoLabel, TodoState,
    };
    let store = yi_runtime::plan::store::PlanStore::open(root.join("plans"))?;
    let plan = Plan::opening(
        PlanId::new("hold-the-invariant")?,
        GoalText::new("hold the invariant")?,
        PlanTier::Root,
        vec![Todo {
            state: TodoState::Done {
                output: None,
                resolution: None,
            },
            delegation: Some(Delegation {
                spec: SpawnSpec {
                    role: None,
                    model: None,
                    effort: None,
                    tools: Vec::new(),
                    isolation: None,
                    budget: None,
                    wall: None,
                    parent_close: None,
                    deadline_s: None,
                    extra: serde_json::Map::new(),
                },
                accept: Check::Command(check.to_owned()),
                output: None,
                context: Vec::new(),
                note: None,
                extra: serde_json::Map::new(),
            }),
            ..Todo::pending(TodoLabel::new(label)?)
        }],
    );
    store.write(&plan)?;
    Ok(())
}

/// Rows are written by a child, and the check they name is a shell command:
/// adjudicating per row lets a ledger multiply one command by its row count.
#[test]
fn rows_naming_one_task_adjudicate_on_a_single_check_run() -> TestResult {
    let dir = Scratch::new("yi-drain-once")?;
    let tally = dir.join("runs");
    let (plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("ship the fix", None, None, None)?;
    seed_plan(&plans, &format!("echo run >> {}", tally.display()))?;
    own(&store, "hold-the-invariant")?;
    let handle = store_handle(&store);
    for fingerprint in ["aaa", "bbb", "ccc"] {
        let mut row = high_row();
        row.fingerprint = fingerprint.to_owned();
        record_discovery(&handle, &row)?;
    }

    service.update("complete")?;
    assert_eq!(
        std::fs::read_to_string(&tally)?.lines().count(),
        1,
        "three rows naming t1 must cost one check run, not one each"
    );
    Ok(())
}

/// Dies with every row printing the check's whole evidence: three rows on one red task were
/// three copies of a 16 KiB view.
#[test]
fn rows_naming_one_red_task_print_its_evidence_once() -> TestResult {
    let (plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("ship the fix", None, None, None)?;
    seed_plan(&plans, &format!("cat '{RED_PYTEST}'; exit 1"))?;
    own(&store, "hold-the-invariant")?;
    let handle = store_handle(&store);
    for fingerprint in ["aaa", "bbb", "ccc"] {
        let mut row = high_row();
        row.fingerprint = fingerprint.to_owned();
        record_discovery(&handle, &row)?;
    }
    let error = service.update("complete").err().ok_or("must refuse")?;
    for fingerprint in ["aaa", "bbb", "ccc"] {
        let named = format!("undrained HIGH discovery {fingerprint}");
        assert!(error.contains(&named), "{named}: {error:.300}");
    }
    assert_eq!(error.matches("collected 400 items").count(), 1);
    let later = "(the same evidence as the first row naming this task, above)";
    assert_eq!(error.matches(later).count(), 2);
    Ok(())
}

fn high_row() -> Discovery {
    let mut extra = serde_json::Map::new();
    extra.insert("source".to_owned(), serde_json::json!("child finder"));
    Discovery {
        text: "the retry loop double-counts".to_owned(),
        violates_check_of: Some(yi_types::plan::TaskId("t1".to_owned())),
        fingerprint: "aaa".to_owned(),
        extra,
    }
}

fn store_handle(store: &yi_session::SharedSession) -> StoreHandle {
    let store = store.clone();
    Arc::new(move || Some(store.clone()))
}

#[test]
fn an_undrained_discovery_refuses_completion_until_its_check_goes_green() -> TestResult {
    let (plans, (service, store, delivered)) = service_with_plans()?;
    service.create("ship the fix", None, None, None)?;
    seed_plan(&plans, "echo t1 still broken; exit 4")?;
    own(&store, "hold-the-invariant")?;
    let handle = store_handle(&store);
    record_discovery(&handle, &high_row())?;
    record_discovery(&handle, &high_row())?;

    let error = service.update("complete").err().ok_or("must refuse")?;
    assert!(
        error.contains("undrained HIGH discovery aaa")
            && error.contains("retry loop double-counts")
            && error.contains("task t1")
            && error.contains("t1 still broken"),
        "the refusal names the row and the evidence that keeps it open: {error}"
    );
    let stored = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(
        stored.status,
        GoalStatus::Active,
        "a refused claim stays open"
    );
    assert_eq!(
        stored.discoveries.len(),
        1,
        "the row survives the refusal (and a repeat record), so the gate keeps holding"
    );

    seed_plan(&plans, "true")?;
    service.update("complete")?;
    let stored = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(stored.status, GoalStatus::Complete);
    assert!(
        stored.discoveries.is_empty(),
        "a drained row leaves the ledger"
    );
    let details = delivered
        .lock()
        .map_err(|error| error.to_string())?
        .iter()
        .find_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                details: Some(details),
                ..
            } if custom_type == "discovery" => Some(details.clone()),
            _ => None,
        })
        .ok_or("a drained row must land as a discovery entry the mining board reads")?;
    assert_eq!(details["drained"], serde_json::json!(true));
    assert_eq!(details["task"], serde_json::json!("t1"));
    assert_eq!(
        details["discovery"]["fingerprint"],
        serde_json::json!("aaa")
    );
    assert_eq!(
        details["discovery"]["source"],
        serde_json::json!("child finder"),
        "unknown discovery fields ride through the ledger verbatim"
    );
    Ok(())
}

#[test]
fn a_row_whose_check_left_the_plan_drains_instead_of_wedging_the_goal() -> TestResult {
    let (plans, (service, store, delivered)) = service_with_plans()?;
    service.create("ship the fix", None, None, None)?;
    seed_plan(&plans, "exit 4")?;
    own(&store, "hold-the-invariant")?;
    record_discovery(&store_handle(&store), &high_row())?;
    // The plan the row named is replaced by one that no longer carries t1.
    seed_plan_of(&plans, "t9", "true")?;
    service.update("complete")?;
    let stored = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(stored.status, GoalStatus::Complete);
    assert!(stored.discoveries.is_empty());
    let reasons = delivered
        .lock()
        .map_err(|error| error.to_string())?
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                details: Some(details),
                ..
            } => Some(details["reason"].clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        vec![serde_json::json!(
            "the check it named is no longer in the plan"
        )],
        "an unresolvable row is drained with its reason, never silently dropped: {reasons:?}"
    );
    Ok(())
}

#[test]
fn a_recorded_row_survives_a_plan_the_gate_cannot_read() -> TestResult {
    let (_plans, (service, store, delivered)) = service_with_plans()?;
    service.create("ship the fix", None, None, None)?;
    record_discovery(&store_handle(&store), &high_row())?;

    let error = service.update("complete").err().ok_or("must refuse")?;
    assert!(
        error.contains("cannot adjudicate 1 recorded discovery row"),
        "an unreadable plan is named as an adjudication failure, not treated as a retired check: {error}"
    );
    let stored = yi_session::lock_session(&store).goal().ok_or("goal")?;
    assert_eq!(
        stored.status,
        GoalStatus::Active,
        "a refused claim stays open"
    );
    assert_eq!(
        stored.discoveries.len(),
        1,
        "a row confirmed red at record time is never drained by a reader that cannot see the plan"
    );
    let drained: Vec<AgentMessage> = delivered
        .lock()
        .map_err(|error| error.to_string())?
        .iter()
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == "discovery")
        })
        .cloned()
        .collect();
    assert!(
        drained.is_empty(),
        "nothing is reported as drained when nothing could be adjudicated: {drained:?}"
    );
    Ok(())
}

#[test]
fn check_gate_ignores_blocked_and_checkless_goals() -> TestResult {
    let (_plans, (service, _store, _delivered)) = service_with_plans()?;
    service.create("blocked path", None, Some("exit 1".to_owned()), None)?;
    // blocked is a report, not a completion claim: no check runs.
    service.update("blocked")?;
    let (_plans, (service, _store, _delivered)) = service_with_plans()?;
    service.create("no check", None, None, None)?;
    service.update("complete")?;
    Ok(())
}

/// D25 at the op seam: the objective edit demands a `user://` citation that
/// resolves to a message carrying genuine user attribution.
#[test]
fn a_goal_edit_requires_an_attributed_user_citation() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("original objective", None, None, None)?;
    {
        let mut session = yi_session::lock_session(&store);
        session.append_message(
            "main",
            AgentMessage::user_input(UserContent::Text("ship the refactor".to_owned()), 1),
        )?;
        session.append_message(
            "main",
            AgentMessage::host_text(
                yi_types::message::HostSource::Notice,
                "host-minted continuation",
                2,
            ),
        )?;
    }
    let uncited = service.set_objective("new objective", None).err();
    assert!(
        uncited.is_some_and(|error| error.contains("no citation")),
        "an uncited goal edit must be refused"
    );
    let forged = service
        .set_objective("new objective", Some("user://2"))
        .err();
    assert!(
        forged
            .as_ref()
            .is_some_and(|error| error.contains("holds 1")),
        "a host-minted message is invisible to the index, so it cannot be cited: {forged:?}"
    );
    let dangling = service
        .set_objective("new objective", Some("user://9"))
        .err();
    assert!(
        dangling.is_some_and(|error| error.contains("does not resolve")),
        "citing a user message that does not exist must be refused"
    );
    let mut marked = yi_session::lock_session(&store).goal().ok_or("a goal")?;
    marked.by_client = true;
    yi_session::lock_session(&store).set_goal(marked)?;
    service.set_objective("new objective", Some("user://1"))?;
    let edited = yi_session::lock_session(&store).goal().ok_or("a goal")?;
    assert_eq!(edited.objective, "new objective");
    assert!(
        !edited.by_client,
        "a client's goal the person rewrote stays the client's to settle"
    );
    Ok(())
}

/// Incident: the goal check counted every user-role message and the resolver
/// only attributed ones, so one host-minted message between two asks made
/// `user://2` name different messages at the two seams.
#[test]
fn a_citation_ordinal_names_the_same_message_at_the_goal_and_the_fetch_seam() -> TestResult {
    let (_plans, (service, store, _delivered)) = service_with_plans()?;
    service.create("original objective", None, None, None)?;
    {
        let mut session = yi_session::lock_session(&store);
        session.append_message(
            "main",
            AgentMessage::user_input(UserContent::Text("first ask".to_owned()), 1),
        )?;
        session.append_message(
            "main",
            AgentMessage::host_text(
                yi_types::message::HostSource::Notice,
                "host-minted continuation",
                2,
            ),
        )?;
        session.append_message(
            "main",
            AgentMessage::user_input(UserContent::Text("second ask".to_owned()), 3),
        )?;
    }
    let inputs = yi_runtime::fetch::user_inputs(&store)?;
    assert_eq!(inputs.len(), 2, "the index skips the host-minted message");
    service.set_objective("new objective", Some("user://2"))?;
    Ok(())
}

/// Dies with a goal continuing forever against a model that never touches the work: each
/// continuation answered text and called no tool, and the goal bought the same run again.
#[tokio::test]
async fn a_goal_releases_its_continuation_after_three_runs_that_changed_nothing() -> TestResult {
    use yi_runtime::goal::QUIET_RUNS_CAP;
    use yi_types::event::{AgentEvent, RunEnd};
    let (_root, (service, store, delivered)) = service_with_plans()?;
    service.create("keep going until proven done", None, None, None)?;
    let answer = faux_assistant_message(vec![faux_text("nothing to do")], StopReason::Stop);
    service.observe(&AgentEvent::AgentStart);
    service.observe(&AgentEvent::MessageStart {
        message: AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
    });
    let turn = |message: AgentMessage, reason: RunEnd| {
        service.observe(&AgentEvent::MessageEnd { message });
        service.observe(&AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: Some(reason),
        });
    };
    turn(answer.clone(), RunEnd::Stop);
    for run in 1..=QUIET_RUNS_CAP {
        service.observe(&AgentEvent::AgentStart);
        turn(answer.clone(), RunEnd::Stop);
        let status = yi_session::lock_session(&store)
            .goal()
            .map(|goal| goal.status);
        if run < QUIET_RUNS_CAP {
            assert!(
                status.is_some_and(|status| status.is_active()),
                "quiet run {run} of {QUIET_RUNS_CAP} leaves the goal active"
            );
        } else {
            assert_eq!(
                status,
                Some(GoalStatus::Blocked),
                "the third run that changed nothing releases the goal"
            );
        }
    }
    let sent = delivered
        .lock()
        .map(|queue| queue.clone())
        .unwrap_or_default();
    let text = |message: &AgentMessage| match message {
        AgentMessage::Custom {
            content: UserContent::Text(text),
            ..
        } => Some(text.clone()),
        _ => None,
    };
    let continuations = sent
        .iter()
        .filter(|message| {
            text(message)
                .is_some_and(|text| text.contains("Continue working toward the active thread goal"))
        })
        .count();
    assert_eq!(
        continuations, 3,
        "the cap is the continuations delivered, and no fourth follows"
    );
    let notice = sent
        .iter()
        .filter_map(text)
        .find(|text| text.contains("goal continuation stopped after"))
        .ok_or("the release says why it stopped")?;
    assert!(
        notice.contains("3 runs that changed nothing (cap 3)") && notice.contains("goal.update"),
        "{notice}"
    );
    Ok(())
}

fn goal_rig() -> Result<(Scratch, yi_session::SharedSession, Arc<GoalService>), Box<dyn Error>> {
    use yi_types::event::AgentEvent;
    let (root, (service, store, _delivered)) = service_with_plans()?;
    service.create("keep going", None, None, None)?;
    service.observe(&AgentEvent::AgentStart);
    service.observe(&AgentEvent::MessageStart {
        message: AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
    });
    Ok((root, store, service))
}

fn goal_run(
    service: &GoalService,
    tool: Option<&str>,
    stop: StopReason,
    reason: yi_types::event::RunEnd,
) {
    use yi_types::event::AgentEvent;
    service.observe(&AgentEvent::AgentStart);
    if let Some(tool) = tool {
        service.observe(&AgentEvent::ToolExecutionStart {
            tool_call_id: "c1".to_owned(),
            tool_name: tool.to_owned(),
            args: json!({"command": "cargo test"}),
        });
    }
    service.observe(&AgentEvent::MessageEnd {
        message: faux_assistant_message(vec![faux_text("ok")], stop),
    });
    service.observe(&AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(reason),
    });
}

fn goal_active(store: &yi_session::SharedSession) -> bool {
    yi_session::lock_session(store)
        .goal()
        .is_some_and(|goal| goal.status.is_active())
}

/// Dies with a productive user run between quiet ones not resetting the count: a goal blocked after
/// three quiet runs in total although work happened between them.
#[tokio::test]
async fn a_productive_user_run_resets_the_quiet_count() -> TestResult {
    use yi_types::event::{AgentEvent, RunEnd};
    let (_root, store, service) = goal_rig()?;
    goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    for _ in 0..2 {
        goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    }
    service.observe(&AgentEvent::MessageStart {
        message: AgentMessage::user_input(UserContent::Text("work".to_owned()), 0),
    });
    goal_run(&service, Some("write"), StopReason::Stop, RunEnd::Stop);
    assert!(
        goal_active(&store),
        "the productive user run itself leaves the goal active"
    );
    for run in 1..=2 {
        goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
        assert!(
            goal_active(&store),
            "quiet run {run} after a working user run leaves the goal active"
        );
    }
    Ok(())
}

/// Dies with read-only exploration buying more continuations: the third quiet run must block
/// whether it called nothing or spent the run reading.
#[test]
fn a_read_only_continuation_counts_as_a_run_that_changed_nothing() -> TestResult {
    use yi_types::event::RunEnd;
    let (_root, store, service) = goal_rig()?;
    goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    for _ in 0..2 {
        goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    }
    goal_run(&service, Some("read"), StopReason::Stop, RunEnd::Stop);
    assert!(!goal_active(&store), "the third quiet continuation blocks");
    Ok(())
}

/// Dies with one goal's quiet count blocking the next goal after its first quiet continuation.
#[test]
fn a_new_goal_starts_with_no_quiet_runs() -> TestResult {
    use yi_types::event::RunEnd;
    let (_root, store, service) = goal_rig()?;
    goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    for _ in 0..2 {
        goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    }
    service.update("complete")?;
    service.create("a fresh objective", None, None, None)?;
    goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    assert!(goal_active(&store), "one quiet run is below the cap");
    Ok(())
}

/// Dies with interrupted continuations counted as runs that changed nothing: three Ctrl-Cs
/// blocked the goal with "3 runs that changed nothing".
#[tokio::test]
async fn an_interrupted_continuation_is_not_a_quiet_run() -> TestResult {
    use yi_types::event::{AgentEvent, RunEnd};
    let (_root, store, service) = goal_rig()?;
    goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    for _ in 0..3 {
        goal_run(&service, None, StopReason::Aborted, RunEnd::Aborted);
        service.observe(&AgentEvent::MessageStart {
            message: AgentMessage::user_input(UserContent::Text("go on".to_owned()), 0),
        });
        goal_run(&service, None, StopReason::Stop, RunEnd::Stop);
    }
    assert!(
        goal_active(&store),
        "an interrupt is the user's, not a run that changed nothing"
    );
    Ok(())
}

/// Dies with the first failed turn blocking the goal: one provider error ended auto-continuation
/// for good, and a run that went on to work never got its chance.
#[tokio::test]
async fn an_error_turn_does_not_block_the_goal_on_its_own() -> TestResult {
    use yi_types::event::{AgentEvent, RunEnd};
    let (_root, (service, store, delivered)) = service_with_plans()?;
    let status = || {
        yi_session::lock_session(&store)
            .goal()
            .map(|goal| goal.status)
    };
    service.create("keep going", None, None, None)?;
    service.observe(&AgentEvent::AgentStart);
    service.observe(&AgentEvent::MessageStart {
        message: AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
    });
    service.observe(&AgentEvent::MessageEnd {
        message: faux_assistant_message(Vec::new(), StopReason::Error),
    });
    service.observe(&AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(RunEnd::Error),
    });
    assert!(
        status().is_some_and(|status| status.is_active()),
        "one failed turn is one quiet run, not a blocked goal"
    );
    let continued = delivered.lock().map(|queue| queue.len()).unwrap_or(0);
    assert_eq!(
        continued, 1,
        "the continuation after the error still goes out"
    );
    service.observe(&AgentEvent::AgentStart);
    service.observe(&AgentEvent::ToolExecutionStart {
        tool_call_id: "c1".to_owned(),
        tool_name: "bash".to_owned(),
        args: json!({"command": "cargo test"}),
    });
    service.observe(&AgentEvent::MessageEnd {
        message: faux_assistant_message(vec![faux_text("ran the tests")], StopReason::Stop),
    });
    service.observe(&AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(RunEnd::Stop),
    });
    assert!(
        status().is_some_and(|status| status.is_active()),
        "a run that called a tool resets the count and the goal stays active"
    );
    Ok(())
}

/// The objective-edit notice shares the `goal_prompt` kind with continuations, so superseding by
/// kind alone dropped the only text telling the model what the user changed and why.
#[test]
fn an_objective_edit_notice_survives_the_continuation_that_follows_it() -> TestResult {
    let (_plans, (service, store, delivered)) = service_with_plans()?;
    service.create("finish the port", None, None, None)?;
    {
        let mut session = yi_session::lock_session(&store);
        session.append_message(
            "main",
            AgentMessage::user_input(UserContent::Text("ship the refactor".to_owned()), 1),
        )?;
    }
    service.set_objective("ship the port «完成»", Some("user://1"))?;
    service.observe(&yi_types::event::AgentEvent::AgentStart);
    service.observe(&yi_types::event::AgentEvent::AgentEnd {
        messages: vec![],
        reason: None,
    });
    let queued: Vec<AgentMessage> = delivered.lock().map_err(|error| error.to_string())?.clone();
    assert_eq!(
        queued.len(),
        2,
        "the edit notices once and the idle delivers one continuation"
    );
    let record = vec![
        AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
        faux_assistant_message(vec![faux_text("working")], StopReason::Stop),
        queued[0].clone(),
        faux_assistant_message(vec![faux_text("edited")], StopReason::Stop),
        queued[1].clone(),
    ];
    let request = yi_context::convert_to_llm(&record);
    let sent: Vec<&str> = request
        .iter()
        .filter_map(|message| match message {
            AgentMessage::User {
                content: UserContent::Text(text),
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        sent.iter()
            .any(|text| text.contains("was edited by the user")),
        "the edit's direction reaches the request that follows it: {sent:?}"
    );
    assert_eq!(
        sent.iter()
            .filter(|text| text.contains("Continue working toward the active thread goal"))
            .count(),
        1,
        "the continuation after the edit is still sent once"
    );
    Ok(())
}

/// A session recorded before the notice marker holds continuations with no details at all.
#[test]
fn continuations_an_older_build_recorded_are_superseded_too() -> TestResult {
    let reply = || faux_assistant_message(vec![faux_text("working")], StopReason::Stop);
    let record = vec![
        AgentMessage::user_input(UserContent::Text("start".to_owned()), 0),
        reply(),
        AgentMessage::host_note("goal_prompt", "Continue old".to_owned(), 1),
        reply(),
        AgentMessage::host_note("goal_prompt", "Continue newest".to_owned(), 2),
    ];
    let sent = yi_context::convert_to_llm(&record);
    let goal: Vec<&AgentMessage> = sent
        .iter()
        .filter(|message| yi_context::internal_source(message) == Some("goal"))
        .collect();
    assert_eq!(
        goal,
        vec![&yi_context::wrap_internal("goal", "Continue newest", 2)]
    );
    Ok(())
}

/// Dies with a client settling or replacing a goal the model set: `_yi/goal` runs as a client's
/// request, so the model's live goal is out of its reach.
#[test]
fn a_client_over_yi_goal_settles_no_goal_the_model_set() -> TestResult {
    let (_plans, (service, _store, _delivered)) = service_with_plans()?;
    service.create("the model's", None, None, None)?;
    let asked = |action: serde_json::Value| -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_value(action).unwrap_or_default()
    };
    let attempts = [
        json!({"action": "update", "status": "blocked"}),
        json!({"action": "update", "status": "complete"}),
        json!({"action": "create", "objective": "mine"}),
    ];
    for attempt in attempts {
        let refused = service.act_for_client(&asked(attempt.clone())).err();
        assert!(
            refused.is_some_and(|why| why.contains("not by a client")),
            "{attempt} reached the model's goal"
        );
    }
    Ok(())
}
