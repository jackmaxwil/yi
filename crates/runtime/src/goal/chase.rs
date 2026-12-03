//! A launcher's check loop, the one `yi ask --check` and a prompt's `_meta.yi.check` both run:
//! each command reruns after the run, and a red one's evidence re-prompts the same session.

use std::path::PathBuf;
use std::time::Instant;

use yi_types::ask_close::{CheckKind, CheckLine};
use yi_types::message::AgentMessage;

use super::{CheckFailure, Checker, DEFAULT_CHECK_TIMEOUT_MS};

/// The re-prompts one loop may spend before the check's red is final.
pub const REPROMPTS: u32 = 3;
const EVIDENCE_LINES: usize = 1;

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
}

impl Release {
    pub const fn kind(self) -> CheckKind {
        match self {
            Self::Green => CheckKind::Green,
            Self::Cap => CheckKind::Cap,
            Self::Deadline => CheckKind::Deadline,
            Self::Ended => CheckKind::Ended,
            Self::Spawn => CheckKind::Spawn,
            Self::Timeout => CheckKind::Timeout,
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

    pub fn record(&self) -> CheckLine {
        let total = self.evidence.lines().count();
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
    reds: u32,
    reprompts: u32,
    evidence: String,
    failed: Option<String>,
}

impl Chase {
    /// Invariant: a launch-walled session's checks run under its wall in its sandbox; any other's
    /// run on the host with no hook, the authority `yi ask --check` always gave them.
    pub fn new(
        session: &crate::AgentSession,
        commands: Vec<String>,
        dir: PathBuf,
        ends: Option<Instant>,
    ) -> Self {
        let wall = session.wall();
        let checker = match wall.binding() && !wall.is_empty() {
            true => Checker::new(None, session.permission_broker(), wall),
            false => Checker::default(),
        };
        Self {
            commands,
            dir,
            checker,
            ends,
            stop: session.abort_flag(),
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

    pub async fn after(&mut self, ended: Option<String>) -> Step {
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
            self.evidence = "the check was stopped by a cancel".to_owned();
            return Step::Release(self.released(Release::Ended, "cancelled".to_owned()));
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
            "a check run outside the session after your last turn did not pass:\n{}\n[… re-prompt {} of {REPROMPTS} (REPROMPTS {REPROMPTS}); past the last, the check is released red]\nFix what it names, make it pass, then stop.",
            self.evidence, self.reprompts
        )
    }

    /// Every check in turn; the first that does not pass is the one the evidence names.
    async fn check_all(&mut self) -> Result<(), CheckFailure> {
        for command in &self.commands {
            let (check, dir) = (command.clone(), self.dir.clone());
            let (checker, stop) = (self.checker.clone(), std::sync::Arc::clone(&self.stop));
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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::Checker;
    use crate::wall::Wall;

    /// Dies with a launch-walled check let through where no sandbox holds it: it would run on the
    /// host past every entry the wall names, where bash in the same session is refused.
    #[test]
    fn a_launch_walled_check_with_no_sandbox_is_refused_naming_it()
    -> Result<(), crate::wall::Unlaunchable> {
        let work = Path::new("/work");
        let checker = |sandbox: Option<yi_tools::Sandbox>, wall: Wall| {
            let (events, _) = tokio::sync::broadcast::channel(1);
            let mode = crate::PermissionMode::Auto;
            let broker = crate::permission::PermissionBroker::new(
                mode,
                work.to_path_buf(),
                Vec::new(),
                None,
                events,
            );
            Checker::new(None, Some(Arc::new(broker.with_sandbox(sandbox))), wall)
        };
        let wall = Wall {
            deny_write: vec![PathBuf::from("/work/secrets")],
            ..Wall::default()
        };
        let launched = wall.clone().launched()?;
        let refused = checker(None, launched.clone()).unconfined(work);
        let refused = refused.unwrap_or_default();
        assert!(refused.contains("no sandbox to give it"), "{refused}");
        let home = Path::new("/nonexistent-home");
        let sandbox = yi_tools::Sandbox::for_workspace(work, home, None);
        assert_eq!(checker(Some(sandbox), launched).unconfined(work), None);
        assert_eq!(checker(None, wall).unconfined(work), None, "a model's wall");
        Ok(())
    }

    /// Dies with the check's own cap unread: a run with 20 s of deadline left would let one
    /// check hold the process for its full ten minutes.
    #[test]
    fn a_check_never_gets_past_the_deadline_reserve() {
        let far = Instant::now().checked_add(Duration::from_secs(3_600));
        assert_eq!(super::budget_ms(far), super::DEFAULT_CHECK_TIMEOUT_MS);
        let near = Instant::now().checked_add(Duration::from_secs(4));
        let budget = super::budget_ms(near);
        assert!(budget <= 4_000, "{budget}");
        assert!(!super::spent(far));
        assert!(super::spent(
            Instant::now().checked_sub(Duration::from_secs(1))
        ));
        assert_eq!(super::budget_ms(None), super::DEFAULT_CHECK_TIMEOUT_MS);
    }
}
