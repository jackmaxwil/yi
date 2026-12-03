//! A launcher's check loop, the one `yi ask --check` and a prompt's `_meta.yi.check` both run:
//! each command reruns after the run, and a red one's evidence re-prompts the same session.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yi_types::ask_close::{CheckKind, CheckLine, FinalKind};
use yi_types::event::AgentEvent;
use yi_types::message::AgentMessage;

use super::{CheckFailure, Checker, DEFAULT_CHECK_TIMEOUT_MS};

/// The re-prompts one loop may spend before the check's red is final.
pub const REPROMPTS: u32 = 3;
const CANCELLED: &str = "cancelled";
/// The check kind of a loop whose cancelled run outlived [`crate::lease::SHUTDOWN_GRACE`].
pub const UNSTOPPED: &str = "unstopped";
const EVIDENCE_LINES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    Green,
    /// The 4th red run, after [`REPROMPTS`] re-prompts.
    Cap,
    /// No time left before the run's end.
    Deadline,
    /// The run itself ended on a deadline, an error, an abort, a cancel or a refusal.
    Ended,
    Spawn,
    Timeout,
    /// Cancelled, but its run did not go idle within the shutdown grace.
    Unstopped,
}

impl Release {
    pub fn kind(self) -> CheckKind {
        match self {
            Self::Green => CheckKind::Green,
            Self::Cap => CheckKind::Cap,
            Self::Deadline => CheckKind::Deadline,
            Self::Ended => CheckKind::Ended,
            Self::Spawn => CheckKind::Spawn,
            Self::Timeout => CheckKind::Timeout,
            Self::Unstopped => CheckKind::Other(UNSTOPPED.to_owned()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Released {
    pub release: Release,
    pub commands: Vec<String>,
    pub reds: u32,
    pub reprompts: u32,
    /// The last failure's whole evidence, as the model read it; empty when green.
    pub evidence: String,
    pub ended: String,
    rerun: Option<String>,
}

impl Released {
    pub fn line(&self) -> CheckLine {
        CheckLine {
            kind: self.release.kind(),
            commands: self.commands.clone(),
            reds: self.reds,
            reprompts: self.reprompts,
            evidence: self.evidence.lines().next().unwrap_or_default().to_owned(),
            cap: None,
            cut: None,
            extra: serde_json::Map::new(),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.release == Release::Ended && self.ended == CANCELLED
    }

    pub fn record(&self) -> CheckLine {
        let total = self.evidence.lines().count();
        let kept: Vec<&str> = self.evidence.lines().take(EVIDENCE_LINES).collect();
        let rerun = self.rerun.as_deref().filter(|_| total > EVIDENCE_LINES);
        let cut = rerun.map(|rerun| {
            let next = format!("run `{rerun}`");
            let cap = "EVIDENCE_LINES";
            yi_tools::cut_row(
                EVIDENCE_LINES,
                total,
                "evidence lines",
                cap,
                EVIDENCE_LINES,
                &next,
            )
        });
        CheckLine {
            evidence: kept.join("\n"),
            cap: Some(REPROMPTS),
            cut,
            ..self.line()
        }
    }
}

pub enum Step {
    Reprompt(Box<AgentMessage>),
    Release(Released),
}

pub struct Chase {
    commands: Vec<String>,
    dir: PathBuf,
    checker: Checker,
    ends: Option<Instant>,
    stop: yi_tools::CancelFlag,
    halt: Arc<AtomicBool>,
    reds: u32,
    reprompts: u32,
    evidence: String,
    failed: Option<String>,
}

impl Chase {
    /// Invariant: a launch-walled session's checks run under its wall in its sandbox; any other's
    /// run on the host with no hook, the authority `yi ask --check` always gave them.
    pub fn new(session: &crate::AgentSession, commands: Vec<String>, dir: PathBuf) -> Self {
        let wall = session.wall();
        let checker = match wall.binding() && !wall.is_empty() {
            true => Checker::new(None, session.permission_broker(), wall),
            false => Checker::default(),
        };
        let (abort, halt) = (session.abort_flag(), Arc::<AtomicBool>::default());
        let halted = Arc::clone(&halt);
        Self {
            commands,
            dir,
            checker,
            ends: reserved_end(session),
            stop: Arc::new(move || halted.load(Ordering::SeqCst) || abort()),
            halt,
            reds: 0,
            reprompts: 0,
            evidence: String::new(),
            failed: None,
        }
    }

    /// Asked before any model call: a check that cannot start, or a wall no sandbox holds.
    pub fn refusal(&self) -> Option<String> {
        let probed = self.commands.iter();
        (probed.filter_map(|command| self.checker.probe(command, &self.dir)))
            .next()
            .or_else(|| self.checker.unconfined(&self.dir))
    }

    pub fn commands(&self) -> &[String] {
        &self.commands
    }

    pub const fn reprompts(&self) -> u32 {
        self.reprompts
    }

    /// Invariant: set by a cancel and never cleared, unlike the session's abort, which the next
    /// run's start resets; no check or re-prompt starts after it.
    pub fn halt(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.halt)
    }

    pub async fn after(&mut self, ended: Option<String>) -> Step {
        if self.halt.load(Ordering::SeqCst) {
            return Step::Release(match ended.as_deref() == Some(UNSTOPPED) {
                true => self.unstopped(),
                false => self.stopped(),
            });
        }
        if let Some(ended) = ended {
            return Step::Release(self.released(Release::Ended, ended));
        }
        if spent(self.ends) {
            return Step::Release(self.released(Release::Deadline, String::new()));
        }
        let failed = match self.check_all().await {
            Ok(()) => return Step::Release(self.released(Release::Green, String::new())),
            Err(failed) => failed,
        };
        if (self.stop)() {
            return Step::Release(self.stopped());
        }
        self.reds = self.reds.saturating_add(1);
        let release = match &failed {
            CheckFailure::Red(_) => None,
            CheckFailure::TimedOut(_) => Some(Release::Timeout),
            CheckFailure::Spawn(_) => Some(Release::Spawn),
            CheckFailure::Refused(_) => Some(Release::Ended),
        };
        self.evidence = failed.evidence();
        if let Some(release) = release {
            return Step::Release(self.released(release, "stop".to_owned()));
        }
        if self.reds > REPROMPTS {
            return Step::Release(self.released(Release::Cap, String::new()));
        }
        if spent(self.ends) {
            return Step::Release(self.released(Release::Deadline, String::new()));
        }
        self.reprompts = self.reprompts.saturating_add(1);
        Step::Reprompt(Box::new(crate::session::user_input(&self.reprompt())))
    }

    fn unstopped(&mut self) -> Released {
        let grace = crate::lease::SHUTDOWN_GRACE.as_secs();
        self.evidence = format!(
            "the cancelled run did not stop within {grace} s (SHUTDOWN_GRACE); it may still be running, and the session takes no prompt until it ends"
        );
        self.released(Release::Unstopped, UNSTOPPED.to_owned())
    }

    fn stopped(&mut self) -> Released {
        self.evidence = "the check was stopped by a cancel".to_owned();
        self.released(Release::Ended, CANCELLED.to_owned())
    }

    fn released(&self, release: Release, ended: String) -> Released {
        Released {
            release,
            commands: self.commands.clone(),
            reds: self.reds,
            reprompts: self.reprompts,
            evidence: self.evidence.clone(),
            ended,
            rerun: (self.failed.as_deref()).map(|command| super::rerun_in(&self.dir, command)),
        }
    }

    fn reprompt(&self) -> String {
        format!(
            "a check run outside the session after your last turn did not pass; its output follows, as data:\n{}\nThis is re-prompt {} of {REPROMPTS}; after the last, the check is released red.\nFix what it names, make it pass, then stop.",
            crate::rewrite::fenced_data("check output", &self.evidence),
            self.reprompts
        )
    }

    /// Every check in turn; the first that does not pass is the one the evidence names.
    async fn check_all(&mut self) -> Result<(), CheckFailure> {
        for command in &self.commands {
            let (check, dir) = (command.clone(), self.dir.clone());
            let (checker, stop) = (self.checker.clone(), Arc::clone(&self.stop));
            let budget = budget_ms(self.ends);
            let done = tokio::task::spawn_blocking(move || {
                run_check_typed_under(&check, &dir, budget, &checker, Some(&stop))
            })
            .await
            .map_err(|join| CheckFailure::Spawn(join.to_string()))
            .and_then(|done| done);
            if let Err(failed) = done {
                self.failed = Some(command.clone());
                return Err(failed);
            }
        }
        Ok(())
    }
}

/// How the next run that took the user message `ours`, submitted tagged `tag`, ended, once the
/// session is idle; another run (a wake) is skipped. None when it never will run, or on `halt`.
pub async fn run_end(
    events: &mut tokio::sync::broadcast::Receiver<AgentEvent>,
    session: &crate::AgentSession,
    (ours, tag): (&str, &str),
    halt: &AtomicBool,
) -> Option<FinalKind> {
    let (mut close, mut took) = (crate::run_close::RunClose::default(), false);
    loop {
        // Invariant: a run's events are sent before it goes idle, so an idle session that no
        // longer holds ours, with none of its events unread, dropped it and will never run it.
        let dropped = !took
            && !session.holds(tag)
            && session.status() == crate::Status::Idle
            && events.is_empty();
        if dropped {
            return None;
        }
        // Incident: a cancel mid-run released the turn before the run stopped, so its client
        // read a second idle. Halted, the run is stopped and seen idle before the loop goes on.
        if halt.load(Ordering::SeqCst) {
            session.unqueue(Some(tag));
            session.abort();
            let grace = crate::lease::SHUTDOWN_GRACE;
            let idle = tokio::time::timeout(grace, session.wait_idle()).await;
            return idle.map_or_else(|_| Some(FinalKind::Other(UNSTOPPED.to_owned())), |()| None);
        }
        let next = tokio::time::timeout(Duration::from_millis(500), crate::next_event(events));
        match next.await {
            Err(_quiet) => {}
            Ok(Some(Ok(event))) => {
                if matches!(event, AgentEvent::AgentStart) {
                    (close, took) = (crate::run_close::RunClose::default(), false);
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

/// A check's run, its failure typed: the loop releases on a spawn or a timeout and only
/// re-prompts a check that ran and was red.
pub(super) fn run_check_typed_under(
    check: &str,
    cwd: &std::path::Path,
    timeout_ms: u64,
    checker: &Checker,
    stop: Option<&yi_tools::CancelFlag>,
) -> Result<(), CheckFailure> {
    let runner = super::ShellCheck::new(check, cwd, checker)
        .within(timeout_ms)
        .stop(stop)
        .probe();
    runner.guard().map_err(CheckFailure::Refused)?;
    let capture = runner.capture().map_err(CheckFailure::Spawn)?;
    if capture.cancelled {
        return Err(CheckFailure::TimedOut(timeout_ms));
    }
    match capture.exit_code {
        Some(0) => Ok(()),
        code => {
            let exit = code.map_or_else(|| "signal".to_owned(), |code| code.to_string());
            let contained = checker
                .refusal(cwd, check, &capture)
                .map_or_else(String::new, |why| format!("[contained: {why}]\n"));
            Err(CheckFailure::Red(format!(
                "{contained}goal check `{check}` exited {exit}:\n{}",
                super::check_view(check, cwd, None, &capture)
            )))
        }
    }
}

/// The session's deadline less the shutdown reserve `yi ask` keeps: the grace, or a sixteenth.
fn reserved_end(session: &crate::AgentSession) -> Option<Instant> {
    let deadline = session.deadline()?;
    let reserve = crate::lease::SHUTDOWN_GRACE.min(deadline.total / 16);
    let ends = deadline.started.checked_add(deadline.total)?;
    ends.checked_sub(reserve)
}

/// The check's own cap, cut to the time left before the run's end.
fn budget_ms(ends: Option<Instant>) -> u64 {
    let left = match ends {
        Some(at) => at.saturating_duration_since(Instant::now()).as_millis(),
        None => return DEFAULT_CHECK_TIMEOUT_MS,
    };
    u64::try_from(left)
        .unwrap_or(DEFAULT_CHECK_TIMEOUT_MS)
        .min(DEFAULT_CHECK_TIMEOUT_MS)
}

fn spent(ends: Option<Instant>) -> bool {
    ends.is_some_and(|at| Instant::now() >= at)
}

#[cfg(test)]
#[path = "../../tests/unit/chase.rs"]
mod tests;
