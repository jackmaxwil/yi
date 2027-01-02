use std::time::{Duration, Instant};

use crate::SHUTDOWN_GRACE;

use yi_runtime::Status;
use yi_runtime::run_close::{RunClose, error_final};
#[cfg(test)]
use yi_runtime::run_close::{final_event, quota_window};
use yi_runtime::session_store::LogMark;
use yi_types::ask_close::{
    AskLine, DeniedLine, FinalKind, FinalLine, LeftoverChild, LeftoversLine, NoAnswerLine,
    OpenRequest,
};
use yi_types::event::{AgentEvent, RunEnd};
use yi_types::message::{AgentMessage, StopReason};
use yi_types::telemetry::ErrorClass;

use super::{
    Args, Refused, Resume, attach_store, build_session, exit_refused, release_lane, render_text,
    session_target, tty,
};

const HOLD_POLL: Duration = Duration::from_millis(500);
const EXIT_DENIED: i32 = 4;

pub(super) fn run(args: &Args) -> i32 {
    use std::io::IsTerminal;
    let mut stop = yi_runtime::stop::Stop::client();
    let deadline = args
        .deadline
        .and_then(|secs| Instant::now().checked_add(Duration::from_secs(secs)));
    let interactive = std::io::stdin().is_terminal();
    let config = ErrorClass::RefusalConfig;
    let prompt = match prompt_text(args) {
        Ok(text) => text,
        Err(why) => return refuse(args.json, 2, &config, &why),
    };
    let runtime = match crate::current_thread() {
        Ok(runtime) => runtime,
        Err(code) => {
            let class = ErrorClass::Harness("runtime".to_owned());
            return early_final(args.json, code, &class, "the async runtime did not start");
        }
    };
    if let Err(refused) = args.name_free() {
        return turned_away(args.json, refused);
    }
    // Session wiring spawns runtime tasks, so the runtime context must exist before it.
    let target = session_target(args);
    let kept = match args.kept(target.exists.then_some(target.id.as_str())) {
        Ok(kept) => kept,
        Err(refused) => {
            return turned_away(args.json, refused);
        }
    };
    let args = &kept;
    let schema = match crate::schema(args) {
        Some(Ok(schema)) => Some(schema),
        Some(Err(error)) => return refuse(args.json, 2, &config, &error),
        None => None,
    };
    let (session, host) = {
        let _guard = runtime.enter();
        let asker = interactive.then(|| tty::asker(stop.clone()));
        // Every spelling of a headless ask (`ask`, bare prompt words) lands here: no tty, no asker.
        match build_session(
            args,
            asker,
            None,
            Some(&target.id),
            false,
            [!interactive, true],
        ) {
            Ok(built) => built,
            Err(refused) => {
                return turned_away(args.json, refused);
            }
        }
    };
    stop.attend(|| {});
    let lane = session.lane();
    // Each live child is revoked under its own `parent_close` once the answer is in: an ask
    // that ends with a worktree child running would otherwise leave its lane held.
    let closing = std::sync::Arc::clone(&host);
    let shutdown = |runtime| {
        crate::end_host(runtime, &closing, left(deadline));
        release_lane(lane.as_deref());
        yi_runtime::spend::drain_settled(deadline);
    };
    let dir = crate::work_dir(lane.as_ref().and_then(|lane| lane.path()), args);
    let reserve = args.deadline.map_or(SHUTDOWN_GRACE, |secs| {
        SHUTDOWN_GRACE.min(Duration::from_secs(secs) / 16)
    });
    let ends = deadline.and_then(|at| at.checked_sub(reserve));
    let chase = (!args.check.is_empty())
        .then(|| yi_runtime::goal::chase::Chase::new(&session, args.check.clone(), dir));
    if let Some(refusal) = chase
        .as_ref()
        .and_then(yi_runtime::goal::chase::Chase::refusal)
    {
        shutdown(runtime);
        return refuse(args.json, 2, &config, &refusal);
    }
    if args.no_tools {
        session.set_tools(Vec::new());
    }
    let attaching = yi_types::trace::span("ask.attach_store");
    let attached = attach_store(args, &session, &target);
    drop(attaching);
    match attached {
        Ok(_id) => {}
        // A requested resume that cannot be honoured is an error; an
        // unavailable store for a fresh turn only costs the recording.
        Err(error) if args.resume == Resume::Fresh => {
            eprintln!("warning: session store unavailable: {error}");
        }
        Err(error) => {
            let store = ErrorClass::Harness("store".into());
            shutdown(runtime);
            return refuse(args.json, 1, &store, &error.to_string());
        }
    }
    let ledger = session.store().map(|store| {
        let mark = yi_runtime::session_store::lock_session(&store).mark();
        (store, mark)
    });
    let modes = Modes {
        json: args.json,
        eval: args.eval,
        no_deltas: args.no_deltas,
        headless: !interactive,
    };
    let json = args.json;
    let (code, last) = runtime.block_on(async move {
        if session
            .prompt_message(yi_runtime::session::user_input(&prompt))
            .is_err()
        {
            let busy = ErrorClass::Harness("busy".into());
            return (refuse(json, 1, &busy, "session busy"), None);
        }
        let screen = Screen {
            session: &session,
            host: &host,
            modes,
            schema: schema.as_ref(),
            ends,
            deadline,
        };
        let run = async {
            let first = stream(&screen).await;
            match chase {
                Some(mut chase) => crate::ask_check::chase(&screen, &mut chase, first).await,
                None => first,
            }
        };
        let outcome = tokio::select! {
            outcome = run => outcome,
            code = stop.next() => stopped(&session, code, deadline).await,
        };
        if let Some((said, line)) = leftovers_now(&session, &host) {
            eprintln!("warning: {said}");
            if json {
                crate::print_json(serde_json::to_string(&AskLine::Leftovers(line)));
            }
        }
        (outcome.code.max(unsaved(&session)), Some(outcome.line))
    });
    if let Some(line) = after_shutdown(last, ledger, || shutdown(runtime)).filter(|_| json) {
        crate::print_json(serde_json::to_string(&AskLine::Final(line)));
    }
    code
}

fn turned_away(json: bool, refused: Refused) -> i32 {
    let (class, reason) = (refused.class.clone(), refused.reason.clone());
    early_final(json, exit_refused(refused), &class, &reason)
}

/// Incident: a review round's prompt passed Linux's 128 KiB cap on one argument (E2BIG), so `-`
/// reads it from stdin.
fn prompt_text(args: &Args) -> Result<String, String> {
    if args.prompt != "-" {
        return Ok(args.prompt.clone());
    }
    let text = std::io::read_to_string(std::io::stdin())
        .map_err(|error| format!("reading the prompt from stdin: {error}"))?;
    match text.is_empty() {
        true => Err("no prompt on stdin".to_owned()),
        false => Ok(text),
    }
}

/// A save the session failed is said once, and the run exits nonzero for it.
fn unsaved(session: &yi_runtime::AgentSession) -> i32 {
    let said = session.take_save_failure();
    if let Some(said) = &said {
        eprintln!("yi: {said}");
    }
    i32::from(said.is_some())
}

/// Invariant: the run's usage is summed only once every row it can still bill has landed:
/// settled cost drains and revoked children attribute theirs during `shutdown`.
fn after_shutdown(
    line: Option<FinalLine>,
    ledger: Option<(yi_runtime::session_store::SharedSession, LogMark)>,
    shutdown: impl FnOnce(),
) -> Option<FinalLine> {
    shutdown();
    let mut line = line?;
    if let Some((store, mark)) = ledger {
        let store = yi_runtime::session_store::lock_session(&store);
        line.usage = Some(store.usage_since(mark));
        line.session_id = Some(yi_types::wire::SessionId(store.metadata().id.clone()));
    }
    Some(line)
}

/// The family a run leaves live, named once after its last turn.
fn leftovers_now(
    session: &yi_runtime::AgentSession,
    host: &yi_runtime::SubagentHost,
) -> Option<(String, LeftoversLine)> {
    let status = host.status();
    let members = status.get("members").and_then(serde_json::Value::as_array);
    let services: Vec<String> = members
        .into_iter()
        .flatten()
        .filter(|member| member["service"] == true)
        .filter_map(|member| member["name"].as_str().map(str::to_owned))
        .collect();
    let family = Family {
        members: &host.states(),
        services: &services,
        requests: &host.open_requests(),
    };
    leftovers(&family, session.pending_count())
}

/// Invariant: a `--json` run that ends before the loop still closes with a `final` line.
fn early_final(json: bool, code: i32, class: &ErrorClass, message: &str) -> i32 {
    if json {
        crate::print_json(serde_json::to_string(&AskLine::Final(error_final(
            class, message,
        ))));
    }
    code
}

pub(super) fn refuse(json: bool, code: i32, class: &ErrorClass, message: &str) -> i32 {
    eprintln!("error: {message}");
    early_final(json, code, class, message)
}

/// D10: `--schema` answers are JSON or a non-zero exit, never prose. The answer is the newest
/// assistant message that holds a matching value: a reader narrates before tool calls and wraps up after.
fn emit_structured(schema: &yi_runtime::schema::Schema, said: &[String], json: bool) -> i32 {
    let error = match yi_runtime::schema::answer(schema, said) {
        Ok(value) => {
            if !json {
                crate::print_json(serde_json::to_string(&value));
            }
            return 0;
        }
        Err(error) => error,
    };
    eprintln!("error: {error}");
    // Incident: a void review round's only evidence was this line; the forge could not keep the session.
    if let Some(text) = said
        .iter()
        .rev()
        .map(|text| text.trim())
        .find(|text| !text.is_empty())
    {
        let (head, total) = (
            text.chars().take(160).collect::<String>(),
            text.chars().count(),
        );
        let kept = total.min(160);
        eprintln!(
            "the newest message began: {head:?} ({kept} of {total} characters; the session file holds the rest)"
        );
    }
    3
}

#[derive(Clone, Copy)]
pub(super) struct Modes {
    pub(super) json: bool,
    pub(super) eval: bool,
    pub(super) no_deltas: bool,
    pub(super) headless: bool,
}

fn left(deadline: Option<Instant>) -> Duration {
    deadline.map_or(SHUTDOWN_GRACE, |at| {
        SHUTDOWN_GRACE.min(at.saturating_duration_since(Instant::now()) / 2)
    })
}

fn holds(working: bool, ends: Option<Instant>) -> bool {
    working && ends.is_none_or(|at| Instant::now() < at)
}

fn patience(holding: bool, ends: Option<Instant>) -> Option<Duration> {
    let left = ends.map(|at| at.saturating_duration_since(Instant::now()));
    match (holding, left) {
        (true, left) => Some(left.map_or(HOLD_POLL, |left| left.min(HOLD_POLL))),
        (false, left) => left,
    }
}

/// One turn: its exit and final line.
pub(super) struct Outcome {
    pub(super) code: i32,
    pub(super) line: FinalLine,
}

/// Everything a turn streams from: the session, its host, how to print, and its clock.
pub(super) struct Screen<'a> {
    pub(super) session: &'a yi_runtime::AgentSession,
    pub(super) host: &'a yi_runtime::SubagentHost,
    pub(super) modes: Modes,
    pub(super) schema: Option<&'a yi_runtime::schema::Schema>,
    pub(super) ends: Option<Instant>,
    pub(super) deadline: Option<Instant>,
}

pub(super) async fn stream(screen: &Screen<'_>) -> Outcome {
    let (session, host, modes, schema, ends, deadline) = (
        screen.session,
        screen.host,
        screen.modes,
        screen.schema,
        screen.ends,
        screen.deadline,
    );
    let held = || host.holds_owner();
    let working = || host.holds_owner() || session.status() != Status::Idle;
    let (mut code, mut line) =
        follow(session.subscribe(), [&held, &working], modes, schema, ends).await;
    if let Some(spent) = session.lease_spent() {
        line = yi_runtime::run_close::leased(line, Some(spent));
        eprintln!("error: {}", line.message.as_deref().unwrap_or_default());
        code = EXIT_QUOTA;
    }
    // Incident: nothing drove the runtime after the deadline, so a looping cell outlived it.
    if session.status() != Status::Idle {
        session.abort();
        let _still_busy_is_left_to_the_shutdown =
            tokio::time::timeout(left(deadline), session.wait_idle()).await;
    }
    Outcome { code, line }
}

/// A run a signal ended, its turn aborted as the screens' quit does.
async fn stopped(
    session: &yi_runtime::AgentSession,
    code: i32,
    deadline: Option<Instant>,
) -> Outcome {
    session.abort();
    let _still_busy_is_left_to_the_shutdown =
        tokio::time::timeout(left(deadline), session.wait_idle()).await;
    let said = format!("stopped by signal {}", code.saturating_sub(128));
    eprintln!("error: {said}");
    let class = ErrorClass::Harness("stopped".to_owned());
    Outcome {
        code,
        line: error_final(&class, &said),
    }
}

struct Family<'a> {
    members: &'a [yi_runtime::family::MemberView],
    services: &'a [String],
    requests: &'a [(String, String, String)],
}

fn leftovers(family: &Family<'_>, undelivered: usize) -> Option<(String, LeftoversLine)> {
    use yi_runtime::family::MemberState;
    let live: Vec<_> = family
        .members
        .iter()
        .filter(|view| !matches!(view.state, MemberState::Finished | MemberState::Failed))
        .map(|view| (view.name.as_str(), view.state.as_str()))
        .collect();
    let (services, requests) = (family.services, family.requests);
    if live.is_empty() && undelivered == 0 && services.is_empty() && requests.is_empty() {
        return None;
    }
    let named: Vec<String> = live
        .iter()
        .map(|(name, state)| format!("{name} ({state})"))
        .collect();
    let asked: Vec<String> = requests
        .iter()
        .map(|(id, asker, respondent)| format!("{id} {asker} → {respondent}"))
        .collect();
    let said = format!(
        "the run ends with {} live child(ren) [{}], {} service(s) [{}], {} open request(s) [{}] and {undelivered} undelivered message(s); they end with it",
        live.len(),
        named.join(", "),
        services.len(),
        services.join(", "),
        requests.len(),
        asked.join(", ")
    );
    let children = live.iter().map(|(name, state)| LeftoverChild {
        name: (*name).to_owned(),
        state: (*state).to_owned(),
        extra: serde_json::Map::new(),
    });
    let requests = requests.iter().map(|(id, asker, respondent)| OpenRequest {
        id: id.clone(),
        from: asker.clone(),
        to: respondent.clone(),
        extra: serde_json::Map::new(),
    });
    let line = LeftoversLine {
        children: children.collect(),
        services: services.to_vec(),
        requests: requests.collect(),
        undelivered: u64::try_from(undelivered).unwrap_or(u64::MAX),
        extra: serde_json::Map::new(),
    };
    Some((said, line))
}

const EXIT_QUOTA: i32 = 4;

/// Incident: a plan child's finish wakes the owner, so it waits, but only on what wakes it (#489).
async fn follow(
    mut events: tokio::sync::broadcast::Receiver<AgentEvent>,
    [held, working]: [&dyn Fn() -> bool; 2],
    Modes {
        json,
        eval,
        no_deltas,
        headless,
    }: Modes,
    schema: Option<&yi_runtime::schema::Schema>,
    ends: Option<Instant>,
) -> (i32, FinalLine) {
    let (mut close, mut exit, mut due) = (RunClose::default(), 0, false);
    let (mut answer, mut said) = (String::new(), Vec::new());
    let (mut holding, mut ended) = (false, false);
    let (mut finished, mut schema_failed) = (false, false);
    let (mut calls, mut denied) = (std::collections::HashMap::new(), None);
    loop {
        let next = match patience(holding, ends) {
            None => yi_runtime::next_event(&mut events).await,
            Some(wait) if wait.is_zero() => {
                ended = true;
                break;
            }
            Some(wait) => {
                match tokio::time::timeout(wait, yi_runtime::next_event(&mut events)).await {
                    Ok(next) => next,
                    Err(_) if holds(holding && working(), ends) => continue,
                    Err(_) => {
                        ended = true;
                        break;
                    }
                }
            }
        };
        let event = match next {
            Some(Ok(event)) => event,
            // A slow reader is not the end of the run: breaking here exited 0 mid-turn.
            Some(Err(gap)) => {
                match serde_json::to_string(&gap) {
                    Ok(line) if json => println!("{line}"),
                    _ => eprintln!(
                        "warning: {} events dropped behind a slow reader",
                        gap.dropped
                    ),
                }
                continue;
            }
            None => break,
        };
        let delta = matches!(event, AgentEvent::MessageUpdate { .. });
        if json
            && !(no_deltas && delta)
            && let Ok(line) = serde_json::to_string(&event)
        {
            println!("{line}");
        }
        close.observe(&event);
        if let Some(chunk) = render_text(&event) {
            if schema.is_some() {
                answer.push_str(&chunk);
            } else if !json {
                let apart = if std::mem::take(&mut due) { "\n\n" } else { "" };
                print!("{apart}{chunk}");
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
        }
        if let AgentEvent::MessageEnd {
            message: AgentMessage::Assistant { content, .. },
        } = &event
        {
            due |= yi_types::message::has_text(content);
            said.push(std::mem::take(&mut answer));
        }
        match &event {
            AgentEvent::ToolExecutionStart {
                tool_call_id, args, ..
            } => {
                calls.insert(tool_call_id.clone(), args.clone());
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                let args = calls.remove(tool_call_id);
                let refused = *is_error
                    && yi_types::event::ToolErrorKind::from_details(&result.details)
                        == Some(yi_types::event::ToolErrorKind::Denied.as_str());
                denied = refused.then(|| {
                    let reason = yi_types::message::join_text(&result.content, "\n");
                    (tool_name.clone(), args.unwrap_or_default(), reason)
                });
            }
            AgentEvent::MessageEnd {
                message:
                    AgentMessage::Assistant {
                        stop_reason: StopReason::Error,
                        error_message,
                        ..
                    },
            } if !json => {
                eprintln!(
                    "error: {}",
                    error_message.as_deref().unwrap_or("provider error")
                );
            }
            AgentEvent::Wait { wait: Some(wait) } => {
                if let Some(warning) = wait.warning() {
                    eprintln!("{warning}");
                }
            }
            AgentEvent::AgentStart if holding => {
                holding = false;
                said.clear();
            }
            AgentEvent::AgentEnd { .. } if held() => holding = true,
            AgentEvent::AgentEnd { .. } => {
                (ended, finished) = (true, true);
                break;
            }
            _ => {}
        }
    }
    if ended && let Some(schema) = schema {
        exit = emit_structured(schema, &said, json);
        schema_failed = exit != 0;
    } else if ended && !json {
        println!();
    }
    if ended
        && headless
        && exit == 0
        && let Some((tool, args, reason)) = denied
    {
        eprintln!("error: the run ended on a denied {tool} call {args}: {reason}");
        if json {
            let extra = serde_json::Map::new();
            crate::print_json(serde_json::to_string(&AskLine::Denied(DeniedLine {
                tool,
                args,
                reason,
                extra,
            })));
        }
        exit = EXIT_DENIED;
    }
    let (how, said_anything) = (close.how(), close.said_anything);
    if ended && eval && !close.final_answer() {
        let stop = close.last_stop.clone().map(|(stop, _)| stop);
        eprintln!("warning: the run ended without a final answer");
        if json {
            crate::print_json(serde_json::to_string(&AskLine::NoAnswer(NoAnswerLine {
                last_stop: stop,
                reason: how.clone(),
                said_anything,
                extra: serde_json::Map::new(),
            })));
        }
    } else if ended && !said_anything && exit == 0 {
        eprintln!("error: the run ended with no assistant text at all");
        exit = 1;
    } else if exit == 0 && how == RunEnd::Error {
        // Incident: `--json` read a stall as success, because the exit carried plain mode's rule.
        exit = 1;
    }
    // Incident: a hold that expired with no `--deadline` set closed as kind `deadline`.
    let deadline = !finished && ends.is_some_and(|at| Instant::now() >= at);
    let mut line = close.final_line(deadline);
    let clean = |line: &FinalLine| matches!(line.kind, FinalKind::Stop | FinalKind::NoAnswer);
    if exit == EXIT_DENIED && clean(&line) {
        let class = ErrorClass::Harness("denied".to_owned());
        line = error_final(&class, "the run ended on a denied tool call");
    }
    // The final line describes the run's exit, so a clean stop whose answer broke the schema is an error.
    if schema_failed {
        line = yi_runtime::run_close::schema_failed(line);
    }
    if line.kind == FinalKind::Quota {
        exit = EXIT_QUOTA;
    }
    (exit, line)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use yi_types::ask_close::FinalKind;
    use yi_types::event::AgentEvent;

    /// Dies with no leftovers report: `mbx-detach` exited 0 with its child mid-work, silently.
    /// Dies too with an idle service and an open request left unnamed (`mbx-service`).
    #[test]
    fn a_run_that_ends_with_a_live_child_names_it() -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::family::{MemberState, MemberView};
        let view = |name: &str, state| MemberView {
            name: name.to_owned(),
            state,
            note: None,
            tools: 0,
            tokens: 0,
            cost: 0.0,
            idle_s: 0,
            worktree: None,
        };
        let members = [
            view("slow", MemberState::Running),
            view("done", MemberState::Finished),
        ];
        let family = |members| super::Family {
            members,
            services: &[],
            requests: &[],
        };
        let (said, line) = super::leftovers(&family(&members), 1).ok_or("nothing reported")?;
        assert!(
            said.contains("slow (running)") && !said.contains("done"),
            "{said}"
        );
        let first = line.children.first().map(|child| child.name.as_str());
        assert_eq!((first, line.undelivered), (Some("slow"), 1));
        assert!(
            super::leftovers(&family(&members[1..]), 0).is_none(),
            "a clean end says nothing"
        );
        let open = [(
            "parent-1".to_owned(),
            "parent".to_owned(),
            "tally".to_owned(),
        )];
        let serving = super::Family {
            members: &members[1..],
            services: &["tally".to_owned()],
            requests: &open,
        };
        let (said, line) = super::leftovers(&serving, 0).ok_or("a service and a request")?;
        assert!(
            said.contains("1 service(s) [tally]") && said.contains("parent-1 parent → tally"),
            "{said}"
        );
        let to = line.requests.first().map(|request| request.to.as_str());
        assert_eq!(to, Some("tally"));
        Ok(())
    }

    /// Dies with the run's usage summed before shutdown: a turn's settled cost lands seconds after
    /// it, so `final` priced the guess and left the billed row out.
    #[test]
    fn the_final_usage_counts_a_row_billed_during_shutdown()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::session_store::{SessionStore, lock_session};
        use yi_types::record::LaneRecord;
        let metadata = yi_types::wire::SessionMetadata {
            id: "s-1".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        };
        let store = std::sync::Arc::new(std::sync::Mutex::new(SessionStore::in_memory(metadata)));
        let mark = lock_session(&store).mark();
        let settle = || {
            let mut usage = yi_types::message::Usage::zero();
            usage.output = 3089;
            let mut session = lock_session(&store);
            let id = session.next_id();
            let settled = LaneRecord::Usage {
                id,
                lane: "main".to_owned(),
                usage,
                cause: "settled".to_owned(),
                run_id: None,
                entry_id: None,
                attempt: None,
                stop_reason: None,
                tool_call_id: None,
                details: None,
                seq: 0,
                timestamp: 0,
            };
            assert!(session.append_record(settled).is_ok());
        };
        let line = super::FinalLine::new(FinalKind::Stop);
        let ledger = Some((std::sync::Arc::clone(&store), mark));
        let line = super::after_shutdown(Some(line), ledger, settle).ok_or("no line")?;
        assert_eq!(line.usage.map(|usage| usage.output), Some(3089));
        assert_eq!(line.session_id.map(|id| id.0), Some("s-1".to_owned()));
        Ok(())
    }

    /// Dies with shutdown tied to a closing line: a run refused as busy has none, and its host
    /// was never ended nor its lane released.
    #[test]
    fn a_run_with_no_closing_line_still_shuts_down() {
        let ran = std::cell::Cell::new(false);
        let line = super::after_shutdown(None, None, || ran.set(true));
        assert!(line.is_none());
        assert!(ran.get(), "shutdown skipped on a run with no closing line");
    }

    /// Dies with the deadline unread: a finish that never settles holds `yi ask` open forever.
    #[test]
    fn a_hold_ends_at_the_deadline() {
        assert!(super::holds(true, None));
        assert!(!super::holds(true, Some(Instant::now())));
        assert!(!super::holds(false, None));
    }

    /// Dies with the deadline read only while holding: a Steer's owner turn ran unbounded.
    /// A run the deadline ends with no assistant text at all exits nonzero and says so.
    #[test]
    fn a_steered_turn_past_the_deadline_ends_the_run() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        events.send(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        })?;
        events.send(AgentEvent::AgentStart)?;
        let always = || true;
        let ends = Instant::now().checked_add(Duration::from_millis(50));
        let modes = super::Modes {
            json: true,
            eval: false,
            no_deltas: false,
            headless: false,
        };
        let run = super::follow(receiver, [&always, &always], modes, None, ends);
        let ran =
            runtime.block_on(async { tokio::time::timeout(Duration::from_secs(5), run).await });
        assert_eq!(
            ran.ok().map(|run| (run.0, run.1.kind)),
            Some((1, FinalKind::Deadline)),
            "the steered turn outlived the deadline"
        );
        drop(events);
        Ok(())
    }

    /// Dies with a final answer demanded of every run: a length stop with text exited 1, and
    /// an eval run with none exited 1, which harbor reads as the agent crashing.
    #[test]
    fn only_a_run_with_no_text_at_all_exits_nonzero_and_never_under_eval()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let cut = faux_assistant_message(vec![faux_text("half an answer")], StopReason::Length);
        let call = faux_tool_call("c1", "bash", serde_json::Map::new());
        let call = faux_assistant_message(vec![call], StopReason::ToolUse);
        let cases = [(cut, false, 0), (call.clone(), false, 1), (call, true, 0)];
        for (message, eval, code) in cases {
            let (events, receiver) = tokio::sync::broadcast::channel(8);
            events.send(AgentEvent::MessageEnd { message })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
            let modes = super::Modes {
                json: true,
                eval,
                no_deltas: false,
                headless: false,
            };
            let run = super::follow(receiver, [&never, &never], modes, None, None);
            assert_eq!(runtime.block_on(run).0, code, "eval {eval}");
        }
        Ok(())
    }

    /// Dies with any provider error setting the exit: a stream error the loop retried and
    /// answered past still exited 1 in plain mode, which a script reads as a failed run.
    #[test]
    fn a_provider_error_the_run_recovered_from_exits_zero() -> Result<(), Box<dyn std::error::Error>>
    {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let error = faux_assistant_message(Vec::new(), StopReason::Error);
        let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        let cases = [
            (vec![error.clone(), answer.clone()], 0),
            (vec![answer, error], 1),
        ];
        for (messages, code) in cases {
            let (events, receiver) = tokio::sync::broadcast::channel(8);
            for message in messages {
                events.send(AgentEvent::MessageEnd { message })?;
            }
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
            let modes = super::Modes {
                json: false,
                eval: false,
                no_deltas: false,
                headless: false,
            };
            let run = super::follow(receiver, [&never, &never], modes, None, None);
            assert_eq!(runtime.block_on(run).0, code);
        }
        Ok(())
    }

    /// Dies with a quota 429 read as plain transport: the run exited 1 or 0 with no reset time,
    /// and a driver could not tell the 5-hour window from a crash.
    #[test]
    fn a_quota_refusal_ends_the_run_with_its_window_and_exit_code()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::faux_assistant_message;
        use yi_types::message::StopReason;
        let text = "HTTP 429 quota exhausted: {\"error\":{\"message\":\"You have reached the 5 hour usage limit, resets at 2026-10-27T18:00:00Z\",\"type\":\"exceeded_current_quota_error\"}}";
        let line = super::final_event(false, false, Some(text));
        assert_eq!(line.kind, FinalKind::Quota);
        assert_eq!(line.window, Some(Some("5h".to_owned())));
        assert_eq!(line.reset, Some(Some("2026-10-27T18:00:00Z".to_owned())));
        let both = "quota exhausted: the 5 hour limit is spent; the weekly limit is fine";
        assert_eq!(super::quota_window(both), Some("5h"));
        assert_eq!(
            super::quota_window("quota exhausted, retry in 15h or 17d"),
            None
        );
        let timeout = super::final_event(
            false,
            false,
            Some("Network Error: timed out reading response"),
        );
        assert_eq!(timeout.kind, FinalKind::Timeout);
        assert_eq!(
            super::final_event(true, true, None).kind,
            FinalKind::Deadline
        );
        assert_eq!(super::final_event(false, true, None).kind, FinalKind::Stop);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let mut message = faux_assistant_message(Vec::new(), StopReason::Error);
        if let yi_types::message::AgentMessage::Assistant { error_message, .. } = &mut message {
            *error_message = Some(text.to_owned());
        }
        for json in [true, false] {
            let (events, receiver) = tokio::sync::broadcast::channel(8);
            events.send(AgentEvent::MessageEnd {
                message: message.clone(),
            })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
            let modes = super::Modes {
                json,
                eval: false,
                no_deltas: false,
                headless: true,
            };
            let run = super::follow(receiver, [&never, &never], modes, None, None);
            assert_eq!(runtime.block_on(run).0, super::EXIT_QUOTA, "json {json}");
        }
        Ok(())
    }

    /// Dies with a `--json` run that answered and then hit a provider error exiting 0: a script
    /// branches on the exit, so a stall the final line named read as a clean run.
    #[test]
    fn a_run_that_ends_on_a_provider_error_exits_non_zero_in_json_too()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::{AgentMessage, StopReason};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let said = faux_assistant_message(vec![faux_text("half the work")], StopReason::Stop);
        let mut stalled = faux_assistant_message(Vec::new(), StopReason::Error);
        if let AgentMessage::Assistant { error_message, .. } = &mut stalled {
            *error_message = Some("timed out reading response after 2 s".to_owned());
        }
        for json in [true, false] {
            let (events, receiver) = tokio::sync::broadcast::channel(8);
            events.send(AgentEvent::MessageEnd {
                message: said.clone(),
            })?;
            events.send(AgentEvent::MessageEnd {
                message: stalled.clone(),
            })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
            let modes = super::Modes {
                json,
                eval: false,
                no_deltas: false,
                headless: true,
            };
            let run = super::follow(receiver, [&never, &never], modes, None, None);
            let (code, line) = runtime.block_on(run);
            assert_eq!(code, 1, "json {json}");
            assert_eq!(line.kind, FinalKind::Timeout, "json {json}");
            assert!(
                line.message
                    .as_deref()
                    .is_some_and(|text| text.contains("timed out reading response after 2 s")),
                "json {json}: {line:?}"
            );
        }
        Ok(())
    }

    /// Dies with an interactive user's own "no" read as a refusal nobody could answer, or a
    /// denial the model got past held against the run: only a headless run that ends on one exits 4.
    #[test]
    fn only_a_headless_run_that_ends_on_a_refused_call_exits_4()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        let cases = [
            (true, vec![true], 4),
            (false, vec![true], 0),
            (true, vec![true, false], 0),
        ];
        for (headless, calls, code) in cases {
            let (events, receiver) = tokio::sync::broadcast::channel(16);
            for (n, refused) in calls.into_iter().enumerate() {
                let (id, kind) = (format!("c{n}"), refused.then_some("denied"));
                let start = json!({"type": "tool_execution_start", "toolCallId": id,
                    "toolName": "bash", "args": {"command": format!("run {n}")}});
                let end = json!({"type": "tool_execution_end", "toolCallId": id, "toolName": "bash",
                    "result": {"content": [], "details": {"errorKind": kind}}, "isError": refused});
                for wire in [start, end] {
                    events.send(serde_json::from_value(wire)?)?;
                }
            }
            events.send(AgentEvent::MessageEnd {
                message: answer.clone(),
            })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
            let modes = super::Modes {
                json: true,
                eval: false,
                no_deltas: false,
                headless,
            };
            let run = super::follow(receiver, [&never, &never], modes, None, None);
            assert_eq!(runtime.block_on(run).0, code, "headless {headless}");
        }
        Ok(())
    }

    /// Dies with `final` built from the loop alone: a clean stop whose answer broke `--schema`
    /// exited 1 yet closed as `stop`, which a driver branching on `kind` read as success.
    #[test]
    fn a_schema_failure_closes_the_run_as_an_error() -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::StopReason;
        let path =
            std::env::temp_dir().join(format!("yi-final-schema-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"type":"object","required":["n"]}"#)?;
        let schema = yi_runtime::schema::Schema::load(&path.to_string_lossy())?;
        std::fs::remove_file(&path)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let answer = faux_assistant_message(vec![faux_text("{\"m\":1}")], StopReason::Stop);
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        events.send(AgentEvent::MessageEnd { message: answer })?;
        events.send(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        })?;
        let modes = super::Modes {
            json: true,
            eval: false,
            no_deltas: false,
            headless: true,
        };
        let run = super::follow(receiver, [&never, &never], modes, Some(&schema), None);
        let (code, line) = runtime.block_on(run);
        assert_ne!(code, 0);
        assert_eq!(
            (line.kind, line.class.as_deref()),
            (FinalKind::Error, Some("harness:schema"))
        );
        Ok(())
    }

    /// Dies with a run held for its children answering `--schema` from what it said before the
    /// hold: only the texts of the run that closes it count, as before the shared fold.
    #[test]
    fn a_held_runs_schema_answer_is_read_from_the_run_that_closes_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::StopReason;
        let schema = yi_runtime::schema::Schema::from_value(
            serde_json::json!({"type": "object", "required": ["n"]}),
        )?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (events, receiver) = tokio::sync::broadcast::channel(16);
        for text in ["{\"n\": 1}", "the child is still working"] {
            events.send(AgentEvent::AgentStart)?;
            let said = faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
            events.send(AgentEvent::MessageEnd { message: said })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?;
        }
        let ends = std::cell::Cell::new(0_u8);
        let held = || {
            ends.set(ends.get().saturating_add(1));
            ends.get() == 1
        };
        let working = || false;
        let modes = super::Modes {
            json: true,
            eval: false,
            no_deltas: false,
            headless: true,
        };
        let run = super::follow(receiver, [&held, &working], modes, Some(&schema), None);
        let (code, line) = runtime.block_on(run);
        assert_ne!(code, 0, "the closing run said no value");
        assert_eq!(line.class.as_deref(), Some("harness:schema"));
        Ok(())
    }

    /// Dies with `--schema` reading a reply anywhere but its streamed text, as it did before
    /// `yi ask` and the ACP worker shared a run's fold: the pieces hold the value, the final
    /// message does not.
    #[test]
    fn a_schema_answer_is_read_from_the_streamed_text() -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::event::AssistantMessageEvent;
        use yi_types::message::StopReason;
        let schema = yi_runtime::schema::Schema::from_value(
            serde_json::json!({"type": "object", "required": ["n"]}),
        )?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (events, receiver) = tokio::sync::broadcast::channel(16);
        events.send(AgentEvent::AgentStart)?;
        events.send(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::TextDelta {
                content_index: 0,
                delta: "{\"n\": 1}".to_owned(),
            },
        })?;
        let said = faux_assistant_message(vec![faux_text("prose")], StopReason::Stop);
        events.send(AgentEvent::MessageEnd { message: said })?;
        events.send(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        })?;
        let (held, working) = (|| false, || false);
        let modes = super::Modes {
            json: true,
            eval: false,
            no_deltas: false,
            headless: true,
        };
        let run = super::follow(receiver, [&held, &working], modes, Some(&schema), None);
        let (code, line) = runtime.block_on(run);
        assert_eq!((code, line.kind), (0, FinalKind::Stop));
        Ok(())
    }

    /// Dies with a later provider error replacing the distinct refusal exit a script depends on.
    #[test]
    fn a_refusal_followed_by_a_provider_error_still_exits_4()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;
        use yi_runtime::faux::faux_assistant_message;
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        for wire in [
            json!({"type": "tool_execution_end", "toolCallId": "c0", "toolName": "bash",
                "result": {"content": [], "details": {"errorKind": "denied"}}, "isError": true}),
            serde_json::to_value(AgentEvent::MessageEnd {
                message: faux_assistant_message(Vec::new(), StopReason::Error),
            })?,
            serde_json::to_value(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: None,
            })?,
        ] {
            events.send(serde_json::from_value(wire)?)?;
        }
        let never = || false;
        let modes = super::Modes {
            json: false,
            eval: false,
            no_deltas: false,
            headless: true,
        };
        assert_eq!(
            runtime
                .block_on(super::follow(receiver, [&never, &never], modes, None, None))
                .0,
            4
        );
        Ok(())
    }

    /// Dies with every run that was not closed by `AgentEnd` called a deadline: the owner's
    /// hold expired once its children finished, no `--deadline` was set, and `final` said so.
    #[test]
    fn a_hold_that_expires_closes_the_run_as_a_stop_not_a_deadline()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        events.send(AgentEvent::MessageEnd { message: answer })?;
        events.send(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        })?;
        let (held, never) = (std::cell::Cell::new(true), || false);
        let holds_once = || held.replace(false);
        let modes = super::Modes {
            json: true,
            eval: false,
            no_deltas: false,
            headless: true,
        };
        let run = super::follow(receiver, [&holds_once, &never], modes, None, None);
        let (code, line) = runtime.block_on(run);
        assert_eq!((code, line.kind), (0, FinalKind::Stop));
        Ok(())
    }

    /// Dies with half of `--deadline`'s remainder: a blocking request held an early exit.
    #[test]
    fn the_runtime_shutdown_never_waits_past_its_grace() {
        let far = Instant::now().checked_add(Duration::from_secs(600));
        assert!(super::left(far) <= super::SHUTDOWN_GRACE);
        let near = Instant::now().checked_add(Duration::from_secs(4));
        assert!(super::left(near) <= Duration::from_secs(2));
    }

    /// Dies with the exit read from the last reply alone: an `agent_end` whose reason is an error
    /// still closes as `error` and exits 1, whatever the reply before it said.
    #[test]
    fn the_end_reason_decides_the_exit_over_the_last_reply()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::event::RunEnd;
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let never = || false;
        let answer = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        for json in [true, false] {
            let (events, receiver) = tokio::sync::broadcast::channel(8);
            events.send(AgentEvent::MessageEnd {
                message: answer.clone(),
            })?;
            events.send(AgentEvent::AgentEnd {
                messages: Vec::new(),
                reason: Some(RunEnd::Error),
            })?;
            let modes = super::Modes {
                json,
                eval: false,
                no_deltas: false,
                headless: true,
            };
            let (code, line) =
                runtime.block_on(super::follow(receiver, [&never, &never], modes, None, None));
            assert_eq!(line.kind, FinalKind::Error, "json {json}");
            assert_eq!(code, 1, "either mode exits 1 on it: json {json}");
        }
        Ok(())
    }

    /// Dies with the last reply's stop reason overriding the run's own clean end: text was present,
    /// yet a deferred reply closed an answered run as `no_answer`.
    #[test]
    fn a_clean_end_with_text_answers_despite_the_last_reply_stop()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_runtime::faux::{faux_assistant_message, faux_text};
        use yi_types::event::RunEnd;
        use yi_types::message::StopReason;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let answer =
            faux_assistant_message(vec![faux_text("deferred but said")], StopReason::Deferred);
        let (events, receiver) = tokio::sync::broadcast::channel(8);
        events.send(AgentEvent::MessageEnd {
            message: answer.clone(),
        })?;
        events.send(AgentEvent::AgentEnd {
            messages: vec![answer],
            reason: Some(RunEnd::Stop),
        })?;
        let never = || false;
        let modes = super::Modes {
            json: true,
            eval: true,
            no_deltas: false,
            headless: true,
        };
        let (_code, line) =
            runtime.block_on(super::follow(receiver, [&never, &never], modes, None, None));
        assert_eq!(line.kind, FinalKind::Stop);
        Ok(())
    }
}
