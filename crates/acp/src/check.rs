//! A prompt's `_meta.yi.check`: the runtime's check loop around the runs it prompts, and the one
//! record the forwarder holds back until the loop releases (#2450).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use yi_runtime::AgentSession;
use yi_runtime::goal::chase::{Chase, Step};
use yi_runtime::run_close::RunClose;
use yi_types::ask_close::{CheckLine, FinalKind};
use yi_types::event::AgentEvent;

pub(crate) type Released = (u32, CheckLine);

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

pub(crate) fn spawn(
    session: Arc<AgentSession>,
    mut events: Receiver<AgentEvent>,
    mut chase: Chase,
    checks: &Checks,
) {
    let done = checks.done.clone();
    tokio::spawn(async move {
        let mut runs: u32 = 1;
        let mut ended = end_of(run_end(&mut events, &session).await);
        let released = loop {
            let prompt = match chase.after(ended.take()).await {
                Step::Release(released) => break released,
                Step::Reprompt(prompt) => prompt,
            };
            if session.prompt_message(*prompt).is_err() {
                ended = Some("stop".to_owned());
                continue;
            }
            runs = runs.saturating_add(1);
            ended = end_of(run_end(&mut events, &session).await);
        };
        let _closed_session_reads_no_record = done.send((runs, released.record()));
    });
}

async fn run_end(events: &mut Receiver<AgentEvent>, session: &AgentSession) -> Option<FinalKind> {
    let mut close = RunClose::default();
    loop {
        match yi_runtime::next_event(events).await {
            Some(Ok(event)) => {
                close.observe(&event);
                if matches!(event, AgentEvent::AgentEnd { .. }) {
                    break;
                }
            }
            // A gap may have dropped the end: the run is judged at idle on what was folded.
            Some(Err(_gap)) => break,
            None => return None,
        }
    }
    session.wait_idle().await;
    Some(close.final_line(false).kind)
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
