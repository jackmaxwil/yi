//! A prompt's `_meta.yi.check`: the runtime's check loop around the runs it prompts, and the one
//! record the forwarder holds back until the loop releases (#2450).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use agent_client_protocol_schema::v2 as acp;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use yi_runtime::AgentSession;
use yi_runtime::goal::chase::{Chase, Step};
use yi_runtime::run_close::RunClose;
use yi_runtime::session_store::LogMark;
use yi_types::ask_close::{CheckLine, FinalKind};
use yi_types::event::AgentEvent;
use yi_types::message::AgentMessage;

const NEVER_RUNS: Duration = Duration::from_secs(5);

/// The loop's line for the record, and whether a cancel ended it.
pub(crate) type Released = (CheckLine, bool);

#[derive(Clone)]
pub(crate) struct Checks {
    open: Arc<Mutex<Option<Open>>>,
    pub(crate) done: UnboundedSender<Released>,
}

/// The one checked loop a session has open: its commands, its prompt's id, and its cancel.
struct Open {
    commands: String,
    message_id: String,
    halt: Arc<AtomicBool>,
}

/// Invariant: read off the raw frame, since the lenient `_meta` parse reads a malformed list as
/// none, and that prompt would run unchecked while its client waits on a check.
pub(crate) fn commands(params: &Value) -> Result<Vec<String>, String> {
    let Some(given) = params
        .pointer("/_meta/yi/check")
        .filter(|given| !given.is_null())
    else {
        return Ok(Vec::new());
    };
    let commands: Vec<String> = serde_json::from_value(given.clone())
        .map_err(|error| format!("_meta.yi.check takes a list of commands: {error}"))?;
    match commands.iter().any(|command| command.trim().is_empty()) {
        true => Err("_meta.yi.check: a command is empty".to_owned()),
        false => Ok(commands),
    }
}

/// Invariant: the loop always sends its release, whatever ended it, and the forwarder never
/// waits for anything more, so the hold cannot outlive the loop.
pub(crate) fn spawn(
    session: Arc<AgentSession>,
    mut events: Receiver<AgentEvent>,
    (mut chase, prompt): (Chase, String),
    checks: &Checks,
) {
    let (done, halt) = (checks.done.clone(), chase.halt());
    tokio::spawn(async move {
        let mut ended = end_of(run_end(&mut events, &session, &prompt).await);
        let released = loop {
            let reprompt = match chase.after(ended.take()).await {
                Step::Release(released) => break released,
                Step::Reprompt(reprompt) => *reprompt,
            };
            if halt.load(Ordering::SeqCst) {
                continue;
            }
            let ours = reprompt.plain_text();
            // Incident: events piled up while the check ran could lag the reader past the start
            // of this run, judging it before it began; read from here on.
            events = events.resubscribe();
            if session.submit_alone(reprompt).is_err() {
                ended = Some("stop".to_owned());
                continue;
            }
            if halt.load(Ordering::SeqCst) {
                session.abort();
            }
            ended = end_of(run_end(&mut events, &session, &ours).await);
        };
        let cancelled = released.cancelled();
        let _closed_session_reads_no_record = done.send((released.record(), cancelled));
    });
}

/// How the next run that took the user message `ours` ended, once the session is idle; a run
/// that did not take it (a wake, another prompt) is skipped. None when it never will run.
async fn run_end(
    events: &mut Receiver<AgentEvent>,
    session: &AgentSession,
    ours: &str,
) -> Option<FinalKind> {
    let (mut close, mut took, mut idle_since) = (RunClose::default(), false, None);
    loop {
        // Invariant: a queued run starts the moment the session goes idle, so idle with ours
        // untaken for this long means it was dropped, whatever else sits in the queue.
        match !took && session.status() == yi_runtime::Status::Idle {
            true if idle_since.get_or_insert_with(Instant::now).elapsed() >= NEVER_RUNS => {
                return None;
            }
            true => {}
            false => idle_since = None,
        }
        let next = tokio::time::timeout(Duration::from_millis(500), yi_runtime::next_event(events));
        match next.await {
            Err(_quiet) => {}
            Ok(Some(Ok(event))) => {
                if matches!(event, AgentEvent::AgentStart) {
                    (close, took) = (RunClose::default(), false);
                }
                took |= taken(&event, ours);
                close.observe(&event);
                if matches!(event, AgentEvent::AgentEnd { .. }) && took {
                    break;
                }
            }
            // A gap may have dropped the end: the run is judged at idle on what was folded.
            Ok(Some(Err(_gap))) => break,
            Ok(None) => return None,
        }
    }
    session.wait_idle().await;
    Some(close.final_line(false).kind)
}

fn taken(event: &AgentEvent, ours: &str) -> bool {
    let user = |message: &AgentMessage| {
        matches!(message, AgentMessage::User { .. }) && message.plain_text() == ours
    };
    match event {
        AgentEvent::MessageEnd { message } => user(message),
        AgentEvent::AgentEnd { messages, .. } => messages.iter().any(user),
        _ => false,
    }
}

fn end_of(kind: Option<FinalKind>) -> Option<String> {
    match kind {
        Some(FinalKind::Stop) => None,
        Some(kind) => Some(
            serde_json::to_string(&kind)
                .unwrap_or_default()
                .trim_matches('"')
                .to_owned(),
        ),
        None => Some("closed".to_owned()),
    }
}

impl Checks {
    pub(crate) fn new(done: UnboundedSender<Released>) -> Self {
        Self {
            open: Arc::default(),
            done,
        }
    }

    fn now(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_open(&self) -> bool {
        self.now().is_some()
    }

    /// Invariant: opened before the prompt is submitted, so the forwarder holds even its first end.
    pub(crate) fn open(&self, commands: &[String], message_id: &str, halt: Arc<AtomicBool>) {
        *self.now() = Some(Open {
            commands: commands.join("`, `"),
            message_id: message_id.to_owned(),
            halt,
        });
    }

    pub(crate) fn close(&self) {
        *self.now() = None;
    }

    /// Incident: a prompt sent while a check ran started a run that changed the tree the check
    /// read, and its caller was answered with the loop's text and check. Every prompt waits.
    pub(crate) fn refusal(&self) -> Option<(i64, String)> {
        let open = self.now();
        let commands = &open.as_ref()?.commands;
        let why = format!(
            "_meta.yi.check: the session is checking `{commands}` for an earlier prompt; a prompt waits until that check releases"
        );
        Some((crate::INVALID_PARAMS, why))
    }

    /// A cancel, or a refusal of the checked prompt itself, stops its loop for good.
    pub(crate) fn halt(&self, message_id: Option<&str>) {
        if let Some(open) = self.now().as_ref()
            && message_id.is_none_or(|id| id == open.message_id)
        {
            open.halt.store(true, Ordering::SeqCst);
        }
    }
}

/// The run ends a checked prompt's loop has seen: their idle waits for the release, their log
/// spans join into one.
#[derive(Default)]
pub(crate) struct Hold {
    idle: Option<acp::SessionUpdate>,
    span: Option<(LogMark, LogMark)>,
}

impl Hold {
    pub(crate) fn end(
        &mut self,
        updates: &mut Vec<acp::SessionUpdate>,
        span: Option<(LogMark, LogMark)>,
    ) {
        self.span = match (self.span, span) {
            (Some((from, _)), Some((_, to))) => Some((from, to)),
            (kept, None) => kept,
            (None, now) => now,
        };
        if let Some(at) = updates.iter().position(idle) {
            self.idle = Some(updates.remove(at));
        }
    }

    /// The idle to send now, whatever ends were seen: none, after a gap, still releases.
    pub(crate) fn release(
        self,
        cancelled: bool,
    ) -> (acp::SessionUpdate, Option<(LogMark, LogMark)>) {
        let fresh =
            || acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(acp::IdleStateUpdate::new()));
        let idle = match cancelled {
            true => acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(
                acp::IdleStateUpdate::new().stop_reason(acp::StopReason::Cancelled),
            )),
            false => self.idle.unwrap_or_else(fresh),
        };
        (idle, self.span)
    }
}

fn idle(update: &acp::SessionUpdate) -> bool {
    matches!(
        update,
        acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(_))
    )
}

#[cfg(test)]
mod tests {
    /// Dies with a release that waits for a run end the forwarder never read: after a gap
    /// dropped it, the turn hung and the session stayed checking. The release sends an idle.
    #[test]
    fn a_release_after_a_gap_that_dropped_every_end_still_sends_the_idle() {
        let hold = super::Hold::default();
        let (idle, span) = hold.release(false);
        assert!(super::idle(&idle), "{idle:?}");
        assert!(span.is_none());
        let (cancelled, _) = super::Hold::default().release(true);
        let json = serde_json::to_value(&cancelled).unwrap_or_default();
        assert_eq!(json["stopReason"], "cancelled", "{json}");
    }
}
