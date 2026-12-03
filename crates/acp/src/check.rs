//! A prompt's `_meta.yi.check`: the runtime's check loop around the runs it prompts, and the one
//! record the forwarder holds back until the loop releases (#2450).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol_schema::v2 as acp;
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use yi_runtime::AgentSession;
use yi_runtime::goal::chase::{Chase, Step, run_end};
use yi_runtime::session_store::LogMark;
use yi_types::ask_close::{CheckLine, FinalKind};
use yi_types::event::AgentEvent;

/// The loop's line for the record, and whether a cancel ended it.
pub(crate) type Released = (CheckLine, bool);

#[derive(Clone)]
pub(crate) struct Checks {
    open: Arc<Mutex<Option<Open>>>,
    pub(crate) done: UnboundedSender<Released>,
}

/// The one checked loop a session has open: its prompt's id, and its cancel.
struct Open {
    message_id: String,
    halt: Arc<AtomicBool>,
    /// Released, but its cancelled run outlived the shutdown grace and still runs.
    unstopped: bool,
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
    (mut chase, prompt, tag): (Chase, String, String),
    checks: &Checks,
) {
    let halt = chase.halt();
    let unpaused = Arc::clone(&session);
    let mut owed = Owed {
        done: Some(checks.done.clone()),
        fallback: fallback(chase.commands()),
        unpause: Some(Box::new(move || unpaused.pause_wakes(false))),
    };
    tokio::spawn(async move {
        let mut ended = end_of(run_end(&mut events, &session, (&prompt, &tag), &halt).await);
        let released = loop {
            let reprompt = match chase.after(ended.take()).await {
                Step::Release(released) => break released,
                Step::Reprompt(reprompt) => *reprompt,
            };
            if halt.load(Ordering::SeqCst) {
                continue;
            }
            let (ours, again) = (
                reprompt.plain_text(),
                format!("{tag}/{}", chase.reprompts()),
            );
            // Incident: events piled up while the check ran could lag the reader past the start
            // of this run, judging it before it began; read from here on.
            events = events.resubscribe();
            if session
                .submit_queued_alone(reprompt, again.clone())
                .is_err()
            {
                session.unqueue(Some(&again));
                ended = Some("stop".to_owned());
                continue;
            }
            if halt.load(Ordering::SeqCst) {
                session.abort();
            }
            ended = end_of(run_end(&mut events, &session, (&ours, &again), &halt).await);
        };
        let cancelled = released.cancelled();
        owed.send((released.record(), cancelled));
    });
}

/// Invariant: the loop's release goes out on every exit, a panic's unwind included; with no
/// forwarder left to unpause the session, the guard does.
struct Owed {
    done: Option<UnboundedSender<Released>>,
    fallback: CheckLine,
    unpause: Option<Box<dyn FnOnce() + Send>>,
}

impl Owed {
    fn send(&mut self, released: Released) {
        let sent = (self.done.take()).is_some_and(|done| done.send(released).is_ok());
        if !sent && let Some(unpause) = self.unpause.take() {
            unpause();
        }
    }
}

impl Drop for Owed {
    fn drop(&mut self) {
        if self.done.is_some() {
            self.send((self.fallback.clone(), false));
        }
    }
}

fn fallback(commands: &[String]) -> CheckLine {
    CheckLine {
        kind: yi_types::ask_close::CheckKind::Ended,
        commands: commands.to_vec(),
        reds: 0,
        reprompts: 0,
        evidence: "the check loop stopped before it released; its result is unknown".to_owned(),
        cap: Some(yi_runtime::goal::chase::REPROMPTS),
        cut: None,
        extra: serde_json::Map::new(),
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
    pub(crate) fn open(&self, message_id: &str, halt: Arc<AtomicBool>) {
        *self.now() = Some(Open {
            message_id: message_id.to_owned(),
            halt,
            unstopped: false,
        });
    }

    /// Incident: unpaused after the close, an old loop switched off the pause a checked prompt
    /// opened in between. The wakes resume first, then the session takes prompts.
    pub(crate) fn finish(&self, unpause: impl FnOnce()) {
        unpause();
        *self.now() = None;
    }

    /// The loop released on a run that did not stop: prompts stay refused until it ends.
    pub(crate) fn outlived(&self) {
        if let Some(open) = self.now().as_mut() {
            open.unstopped = true;
        }
    }

    pub(crate) fn unstopped(&self) -> bool {
        self.now().as_ref().is_some_and(|open| open.unstopped)
    }

    /// Incident: a prompt sent while a check ran started a run that changed the tree the check
    /// read, and its caller was answered with the loop's text and check. Every prompt waits.
    pub(crate) fn refusal(&self) -> Option<(i64, String)> {
        let open = self.now();
        let open = open.as_ref()?;
        let id = &open.message_id;
        let why = match open.unstopped {
            true => format!(
                "_meta.yi.check: the cancelled run of prompt {id} has not stopped; a prompt waits until it ends"
            ),
            false => format!(
                "_meta.yi.check: the session is running the check of prompt {id}; a prompt waits until that check releases"
            ),
        };
        Some((crate::INVALID_PARAMS, why))
    }

    /// A cancel halts the open loop for good, then aborts the run in flight.
    pub(crate) fn cancel(&self, session: &AgentSession) {
        self.halt(None);
        session.abort();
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

/// `_yi/steer`: it joins the run in flight; with none in flight while a check is open, it
/// would start one beside it, so it is refused as a prompt would be.
pub(crate) fn steer(handle: &crate::SessionHandle, params: &Value) -> Result<Value, (i64, String)> {
    if handle.session.status() == yi_runtime::Status::Idle
        && let Some(refused) = handle.checks.refusal()
    {
        return Err(refused);
    }
    let (_, images) = crate::replay::prompt_parts(params);
    let steer: yi_types::acp_method::AcpSteerParams = crate::method::parse(params);
    let prompt = yi_types::message::AgentMessage::user_input_with_images(&steer.text, images);
    handle.session.steer_message(prompt);
    Ok(crate::method::empty())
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

pub(crate) fn idle(update: &acp::SessionUpdate) -> bool {
    matches!(
        update,
        acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(_))
    )
}

#[cfg(test)]
#[path = "../tests/unit/check.rs"]
mod tests;
