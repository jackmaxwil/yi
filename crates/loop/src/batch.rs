//! One message's tool calls: run in order, read-kind runs overlapped, each answered once.

use std::sync::Arc;

use serde_json::Value;
use yi_types::event::{AgentEvent, ToolResult};
use yi_types::message::AgentMessage;

use crate::config::ExecutionMode;
use crate::interrupt::InterruptSignal;
use crate::run::{ExtractedCall, LoopContext};
use crate::tool::{AgentTool, ToolOutcome, error_tool_result};

/// Incident: five child messages held 5,077 calls, which the repeat guard counts as five turns;
/// every other message of 37,539 held 32 or fewer.
const MESSAGE_CALLS: usize = 64;

pub(crate) struct Finalized {
    call: ExtractedCall,
    result: ToolResult,
    is_error: bool,
    stops_message: bool,
}

fn tool_result_message(finalized: &Finalized) -> AgentMessage {
    AgentMessage::ToolResult {
        tool_call_id: finalized.call.id.clone(),
        tool_name: finalized.call.name.clone(),
        content: finalized.result.content.clone(),
        details: Some(finalized.result.details.clone()),
        usage: finalized.result.usage.clone(),
        added_tool_names: None,
        is_error: finalized.is_error,
        timestamp: 0,
    }
}

pub(crate) fn emit_tool_batch_events(
    finalized: &[Finalized],
    emit: &mut (dyn FnMut(AgentEvent) + Send),
) -> Vec<AgentMessage> {
    let mut messages = Vec::new();
    for item in finalized {
        let message = tool_result_message(item);
        emit(AgentEvent::MessageStart {
            message: message.clone(),
        });
        emit(AgentEvent::MessageEnd {
            message: message.clone(),
        });
        messages.push(message);
    }
    messages
}

fn should_terminate(finalized: &[Finalized]) -> bool {
    !finalized.is_empty()
        && finalized
            .iter()
            .all(|item| item.result.terminate == Some(true))
}

async fn execute_one(
    tools: &[Arc<dyn AgentTool>],
    call: ExtractedCall,
    signal: &InterruptSignal,
) -> Finalized {
    let names: Vec<_> = tools.iter().map(|tool| tool.name()).collect();
    let borrowed: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    // One deterministic repair, then the call fails with the real error.
    let resolved = crate::repair::repair_tool_name(&call.name, &borrowed)
        .map(str::to_owned)
        .unwrap_or_else(|| call.name.clone());
    let Some(tool) = tools.iter().find(|tool| tool.name() == resolved.as_str()) else {
        let text = format!("Tool {} not found", call.name);
        return Finalized {
            call,
            result: crate::tool::error_tool_result_kind(
                &text,
                yi_types::event::ToolErrorKind::NotFound,
            ),
            is_error: true,
            stops_message: false,
        };
    };
    if let Err(reason) = tool.validate(&call.arguments) {
        let stops_message = tool.gates_message(&call.arguments);
        return Finalized {
            call,
            result: crate::tool::error_tool_result_kind(
                &reason,
                yi_types::event::ToolErrorKind::InvalidArgs,
            ),
            is_error: true,
            stops_message,
        };
    }
    if signal.is_fired() {
        return Finalized {
            call,
            result: crate::tool::error_tool_result_kind(
                "Operation aborted",
                yi_types::event::ToolErrorKind::Aborted,
            ),
            is_error: true,
            stops_message: false,
        };
    }
    let gates = tool.gates_message(&call.arguments);
    let ToolOutcome { result, is_error } =
        tool.execute(&call.id, call.arguments.clone(), signal).await;
    let stops_message = gates && yi_types::event::shown_failed(is_error, &result.details);
    Finalized {
        call,
        result,
        is_error,
        stops_message,
    }
}

/// Timing and size are stamped where every tool result funnels through, so
/// the session JSONL can answer per-tool latency without an events pipeline.
fn stamp_details(item: &mut Finalized, duration_ms: u64) {
    let out_bytes: usize = item
        .result
        .content
        .iter()
        .map(|block| match block {
            yi_types::message::Content::Text { text, .. } => text.len(),
            _ => 0,
        })
        .sum();
    if let Value::Object(details) = &mut item.result.details {
        details.insert("durationMs".to_owned(), Value::from(duration_ms));
        details
            .entry("outBytes".to_owned())
            .or_insert(Value::from(out_bytes));
    }
}

async fn execute_timed(
    tools: &[Arc<dyn AgentTool>],
    call: ExtractedCall,
    signal: &InterruptSignal,
) -> Finalized {
    let started = std::time::Instant::now();
    let _span = yi_types::trace::span("tool.call").arg("tool", call.name.as_str());
    let mut item = execute_one(tools, call, signal).await;
    let duration = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    stamp_details(&mut item, duration);
    item
}

/// Completed slots are never polled again, and the blocking work underneath
/// runs on tokio's blocking pool, so read-kind batches genuinely overlap.
async fn join_all<F: std::future::Future<Output = Finalized>>(
    mut futures: Vec<std::pin::Pin<Box<F>>>,
) -> Vec<Finalized> {
    use std::task::Poll;
    let mut results: Vec<Option<Finalized>> = futures.iter().map(|_| None).collect();
    let mut filled = 0_usize;
    std::future::poll_fn(|waker_context| {
        for (index, future) in futures.iter_mut().enumerate() {
            if results.get(index).is_some_and(std::option::Option::is_none)
                && let Poll::Ready(value) = future.as_mut().poll(waker_context)
                && let Some(slot) = results.get_mut(index)
            {
                *slot = Some(value);
                filled = filled.saturating_add(1);
            }
        }
        // Invariant: every slot filled is the exit condition, which is what
        // makes the flatten below total rather than a silent drop.
        if filled == futures.len() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    results.into_iter().flatten().collect()
}

/// One message is admitted whole: a call that cannot run stops its siblings before any of them has
/// a side effect, so a refused batch costs one round trip instead of a refusal per call.
fn refusal(tools: &[Arc<dyn AgentTool>], call: &ExtractedCall) -> Option<String> {
    let tool = tools
        .iter()
        .find(|tool| tool.name() == call.name.as_str())?;
    tool.validate(&call.arguments).err()
}

fn fail_one(
    call: ExtractedCall,
    text: &str,
    kind: yi_types::event::ToolErrorKind,
    emit: &mut (dyn FnMut(AgentEvent) + Send),
) -> Finalized {
    emit(AgentEvent::ToolExecutionStart {
        tool_call_id: call.id.clone(),
        tool_name: call.name.clone(),
        args: Value::Object(call.arguments.clone()),
    });
    let item = Finalized {
        call,
        result: crate::tool::error_tool_result_kind(text, kind),
        is_error: true,
        stops_message: false,
    };
    emit(AgentEvent::ToolExecutionEnd {
        tool_call_id: item.call.id.clone(),
        tool_name: item.call.name.clone(),
        result: item.result.clone(),
        is_error: item.is_error,
    });
    item
}

pub(crate) async fn execute_tool_calls(
    context: &LoopContext,
    calls: Vec<ExtractedCall>,
    mode: ExecutionMode,
    signal: &InterruptSignal,
    emit: &mut (dyn FnMut(AgentEvent) + Send),
) -> (Vec<Finalized>, bool) {
    let parallel_ok = |call: &ExtractedCall| {
        mode == ExecutionMode::Parallel
            && context.tools.iter().any(|tool| {
                tool.name() == call.name.as_str()
                    && tool.execution_mode(&call.arguments) == ExecutionMode::Parallel
            })
    };
    let looks = |call: &ExtractedCall| {
        (context.tools.iter()).any(|tool| {
            tool.name() == call.name.as_str() && tool.runs_after_failure(&call.arguments)
        })
    };
    if !signal.is_fired() && calls.len() > MESSAGE_CALLS {
        let sent = calls.len();
        let finalized: Vec<Finalized> = (calls.into_iter().enumerate())
            .map(|(at, call)| {
                let text = match at {
                    0 => format!(
                        "[0 of {sent} calls ran: one message carries at most MESSAGE_CALLS ({MESSAGE_CALLS}); send at most {MESSAGE_CALLS}, the ones that matter first]"
                    ),
                    _ => "[not run: over MESSAGE_CALLS, see the first result]".to_owned(),
                };
                fail_one(call, &text, yi_types::event::ToolErrorKind::NotRun, emit)
            })
            .collect();
        return (finalized, false);
    }
    if !signal.is_fired()
        && let Some((index, why)) = calls
            .iter()
            .enumerate()
            .find_map(|(index, call)| refusal(&context.tools, call).map(|why| (index, why)))
    {
        let name = calls
            .get(index)
            .map_or_else(|| "a call".to_owned(), |call| call.name.clone());
        let mut finalized = Vec::with_capacity(calls.len());
        for (at, call) in calls.into_iter().enumerate() {
            let text = if at == index {
                why.clone()
            } else {
                format!(
                    "Tool call \"{}\" was not executed: this message is admitted whole and {name} cannot run ({why}); fix that call and send the message again",
                    call.name
                )
            };
            let kind = if at == index {
                yi_types::event::ToolErrorKind::InvalidArgs
            } else {
                yi_types::event::ToolErrorKind::NotRun
            };
            finalized.push(fail_one(call, &text, kind, emit));
        }
        let terminate = should_terminate(&finalized);
        return (finalized, terminate);
    }
    let mut finalized: Vec<Finalized> = Vec::new();
    let mut stop_at: Option<usize> = None;
    let mut queue = calls.into_iter().peekable();
    while queue.peek().is_some() {
        // Invariant: after an interrupt every unrun call is answered `Aborted` (D245), so the
        // guard stands aside and execute_one says so.
        if !signal.is_fired()
            && !queue.peek().is_some_and(&looks)
            && let Some(why) = stop_at.and_then(|index| finalized.get(index)).map(not_run)
        {
            let rest = fail_calls(
                queue.next().into_iter().collect(),
                &why,
                Some(yi_types::event::ToolErrorKind::NotRun),
                emit,
            );
            finalized.extend(rest);
            continue;
        }
        // A maximal run of parallel-safe calls overlaps; the first mutating
        // call closes the run, so writes keep today's strict ordering.
        let mut batch: Vec<ExtractedCall> = queue.next().into_iter().collect();
        if batch.first().is_some_and(&parallel_ok) {
            while (queue.peek())
                .is_some_and(|call| parallel_ok(call) && (stop_at.is_none() || looks(call)))
            {
                batch.extend(queue.next());
            }
        }
        for call in &batch {
            emit(AgentEvent::ToolExecutionStart {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                args: Value::Object(call.arguments.clone()),
            });
        }
        let items = join_all(
            batch
                .into_iter()
                .map(|call| Box::pin(execute_timed(&context.tools, call, signal)))
                .collect(),
        )
        .await;
        for item in items {
            emit(AgentEvent::ToolExecutionEnd {
                tool_call_id: item.call.id.clone(),
                tool_name: item.call.name.clone(),
                result: item.result.clone(),
                is_error: item.is_error,
            });
            if stop_at.is_none() && item.stops_message {
                stop_at = Some(finalized.len());
            }
            finalized.push(item);
        }
    }
    let terminate = should_terminate(&finalized);
    (finalized, terminate)
}

fn not_run(failed: &Finalized) -> String {
    format!(
        "{} ({}) failed earlier in this message, and after a failed write or command only reads and searches run; send it again once {} succeeds",
        failed.call.name, failed.call.id, failed.call.name
    )
}

pub(crate) fn fail_calls(
    calls: Vec<ExtractedCall>,
    why: &str,
    kind: Option<yi_types::event::ToolErrorKind>,
    emit: &mut (dyn FnMut(AgentEvent) + Send),
) -> Vec<Finalized> {
    calls
        .into_iter()
        .map(|call| {
            let text = format!("Tool call \"{}\" was not executed: {why}", call.name);
            match kind {
                Some(kind) => fail_one(call, &text, kind, emit),
                None => {
                    let mut item =
                        fail_one(call, &text, yi_types::event::ToolErrorKind::NotRun, emit);
                    item.result = error_tool_result(&text);
                    item
                }
            }
        })
        .collect()
}
