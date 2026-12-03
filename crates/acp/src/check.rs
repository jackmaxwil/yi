//! A prompt's `_meta.yi.check`: the runtime's check loop around the runs it prompts, and the one
//! record the forwarder holds back until the loop releases (#2450).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

/// The loop's line for the record, and whether a cancel ended it.
pub(crate) type Released = (CheckLine, bool);

#[derive(Clone)]
pub(crate) struct Checks {
    pub(crate) open: Arc<AtomicBool>,
    pub(crate) done: UnboundedSender<Released>,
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
    let done = checks.done.clone();
    tokio::spawn(async move {
        let mut ended = end_of(run_end(&mut events, &session, &prompt).await);
        let released = loop {
            let reprompt = match chase.after(ended.take()).await {
                Step::Release(released) => break released,
                Step::Reprompt(reprompt) => *reprompt,
            };
            let ours = reprompt.plain_text();
            if session.submit_alone(reprompt).is_err() {
                ended = Some("stop".to_owned());
                continue;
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
    let (mut close, mut took) = (RunClose::default(), false);
    loop {
        let next = tokio::time::timeout(Duration::from_millis(500), yi_runtime::next_event(events));
        match next.await {
            Err(_quiet) if !took && session.status() == yi_runtime::Status::Idle => {
                if session.pending_count() == 0 {
                    return None;
                }
            }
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
    /// A checked prompt needs the session to itself: one already open, or a run in flight, would
    /// have its run end read as this prompt's.
    pub(crate) fn busy(&self, session: &AgentSession) -> bool {
        self.open.load(Ordering::SeqCst) || session.status() != yi_runtime::Status::Idle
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
