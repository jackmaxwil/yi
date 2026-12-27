use yi_types::event::AgentEvent;
use yi_types::message::AgentMessage;
use yi_types::subagent::{ChildContract, ChildEnded, ChildExit};

use super::{ChildActivity, ChildId, ChildRecord, ChildUpdate};
use crate::family::Phase;
use crate::session::AgentSession;

pub const PARENT_NAME: &str = "parent";
pub(crate) const INTERRUPTED: &str = "interrupted";
pub const PARENT_CLOSED: &str = "parent closed";
pub(crate) const AMBIGUOUS: &str = "names more than one child, so give its full name:";

/// A child's session as a reader holds it: its events, transcript, model and status. It has
/// no abort, prompt or send, so stopping a child is the host's `interrupt` and nothing else.
#[derive(Clone)]
pub struct ChildFeed(std::sync::Arc<AgentSession>);

impl ChildFeed {
    pub fn of(session: std::sync::Arc<AgentSession>) -> Self {
        Self(session)
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<AgentEvent> {
        self.0.subscribe()
    }

    pub fn store(&self) -> Option<yi_session::SharedSession> {
        self.0.store()
    }

    pub fn messages(&self) -> Vec<AgentMessage> {
        self.0.messages()
    }

    pub fn model(&self) -> yi_types::model::Model {
        self.0.model()
    }

    pub fn status(&self) -> crate::session::Status {
        self.0.status()
    }

    /// The files this child is still editing, as [`crate::commit::editing`] reads them.
    pub fn editing(&self, root: &std::path::Path) -> Vec<std::path::PathBuf> {
        crate::commit::editing(&self.0, root)
    }

    pub async fn wait_idle(&self) {
        self.0.wait_idle().await;
    }
}

/// Everything that moves a record: the child's own events, its first poll, a message it sent
/// up, a lane that would not settle, and the one exit it ends on.
pub(crate) enum Step<'a> {
    Event(&'a AgentEvent),
    Started,
    Replied,
    Held(String),
    /// The child's own verdict on its work, which its run's ending then carries.
    Failed(String),
    /// A repossession owns the ending from here: the run's own exit is mute.
    Repossess,
    Pending(String),
    Exit(ChildExit, Option<String>),
    /// A service's next incarnation took the record: the run before it is no ending.
    Respawn,
    /// Another run started on a concluded record: it is live again until its own ending.
    Resumed,
}

/// A child's own `failure` is the only producer of this class so far (D215).
fn red_check() -> ChildExit {
    ChildExit::Failed {
        class: yi_types::subagent::FailClass::RedCheck,
    }
}

const PREVIEW_CHARS: usize = 240;

pub(crate) fn preview(text: &str, name: &str) -> String {
    let (kept, cut) = clamp_words(text, PREVIEW_CHARS, "PREVIEW_CHARS", name);
    format!("{kept}{cut}")
}

pub(crate) fn clamp_words(text: &str, cap: usize, name: &str, child: &str) -> (String, String) {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::mailbox::clamp_parts(&words, cap, name, &format!("read history://{child}"))
}

/// One incarnation's spend: its fresh fold and whether its lease is crossed.
#[derive(Default)]
pub(crate) struct Billing {
    pub(crate) tokens: u64,
    pub(crate) crossed: bool,
}

impl Billing {
    pub(crate) fn charge(&mut self, fresh: u64, cap: Option<u64>) -> bool {
        self.tokens = self.tokens.saturating_add(fresh);
        self.cross(cap)
    }

    /// Invariant: true once, at the fold that passes `cap`; a fold of exactly `cap` runs on.
    pub(crate) fn cross(&mut self, cap: Option<u64>) -> bool {
        if self.crossed || cap.is_none_or(|cap| self.tokens <= cap) {
            return false;
        }
        self.crossed = true;
        true
    }
}

pub(crate) struct ChildRows {
    session_id: Option<String>,
    role: String,
    task: String,
    admitted: std::time::Instant,
    elapsed_ms: Option<u64>,
    pub(crate) end_journaled: bool,
    pub(crate) brief: super::report::Brief,
    pub(crate) report: Option<yi_types::subagent::BriefReport>,
    /// The brief's shape, set for a child `rlm.run` spawned; empty for any other.
    pub(crate) shape: String,
}

impl ChildRows {
    pub(super) fn new(session_id: Option<String>, role: &str, task: String) -> Self {
        Self {
            session_id,
            role: role.to_owned(),
            task,
            admitted: std::time::Instant::now(),
            elapsed_ms: None,
            end_journaled: false,
            brief: super::report::Brief::default(),
            report: None,
            shape: String::new(),
        }
    }
}

impl ChildRecord {
    /// A queued child that owns nothing but its session and lease; the caller hands it the rest.
    pub(super) fn new(
        name: &str,
        session_dir: std::path::PathBuf,
        (contract, lease): (ChildContract, yi_types::lease::Lease),
        standing: super::Standing,
        rows: ChildRows,
        session: &std::sync::Arc<AgentSession>,
    ) -> Self {
        Self {
            family: None,
            session_name: name.to_owned(),
            session_dir,
            contract,
            trail: None,
            spawned_by: None,
            worktree: None,
            container: None,
            disposition: None,
            managed: false,
            standing,
            exit: None,
            phase: Phase::Queued,
            lease,
            parent_close: yi_types::lease::ParentClose::default(),
            deadline_hit: false,
            remote: false,
            activity: ChildActivity::Waiting,
            billed_from: 0,
            tool_use_count: 0,
            spent: Billing::default(),
            cost: 0.0,
            answer_preview: None,
            rows,
            error: None,
            check: None,
            replied: false,
            changed_at_epoch: 0,
            cause: crate::family::Cause::Spawned,
            seen: 0,
            concluding: true,
            concluded_runs: 0,
            carried_on_at: 0,
            session: std::sync::Arc::clone(session),
        }
    }

    pub(crate) fn token_count(&self) -> u64 {
        self.spent.tokens
    }

    /// Invariant: a child is stopped at the reply that crosses its lease, so no turn runs unpriced.
    pub(super) fn charge(&mut self, usage: &yi_types::message::Usage) {
        if self.spent.charge(usage.fresh(), self.lease.tokens) {
            self.session.abort();
        }
    }

    pub(super) fn enforce(&mut self) {
        if self.spent.cross(self.lease.tokens) {
            self.session.abort();
        }
    }

    pub(crate) fn finish(&mut self) {
        if self.rows.elapsed_ms.is_none() {
            self.rows.elapsed_ms =
                Some(u64::try_from(self.rows.admitted.elapsed().as_millis()).unwrap_or(u64::MAX));
        }
    }

    fn cost(&self) -> Option<serde_json::Number> {
        serde_json::Number::from_f64(self.cost).filter(|_| self.cost > 0.0)
    }

    pub(crate) fn ended(&self, child_id: &str, exit: ChildExit) -> ChildEnded {
        ChildEnded {
            name: self.session_name.clone(),
            id: ChildId(child_id.to_owned()),
            exit,
            error: self.error.clone(),
            tokens: self.token_count(),
            elapsed_ms: self.rows.elapsed_ms,
            cost: self.cost(),
            answer_preview: self.answer_preview.clone(),
            report: self.rows.report.clone(),
        }
    }

    pub(crate) fn briefed(&self) -> Option<String> {
        let report = self.rows.report.as_ref()?;
        Some(super::report::render(report, &self.session_name))
    }

    /// The turns this incarnation is billed and counted for: a respawned service keeps its
    /// predecessor's transcript, which was already charged to the lease that ended with it.
    pub(crate) fn billable<'a>(&self, messages: &'a [AgentMessage]) -> &'a [AgentMessage] {
        messages.get(self.billed_from..).unwrap_or_default()
    }
    pub(crate) fn update(&self, child_id: &str) -> ChildUpdate {
        ChildUpdate {
            id: ChildId(child_id.to_owned()),
            name: self.session_name.clone(),
            status: crate::family::read_exit(self.exit).status,
            activity: self.activity.clone(),
            tool_use_count: self.tool_use_count,
            token_count: self.spent.tokens,
            cost: self.cost(),
            answer_preview: self.answer_preview.clone(),
            error: self.error.clone(),
            exit: self.exit,
            flag: None,
            session: self.rows.session_id.clone(),
            role: Some(self.rows.role.clone()),
            task: Some(self.rows.task.clone()),
            elapsed_ms: self.rows.elapsed_ms,
        }
    }

    pub(super) fn runs(&self, session: *const AgentSession) -> bool {
        std::ptr::eq(std::sync::Arc::as_ptr(&self.session), session)
    }

    /// Invariant: the one writer of a record's lifecycle fields. `false` means nothing a
    /// client can see moved; an exit is refused while a repossession owns the ending.
    pub(crate) fn step(&mut self, step: Step<'_>) -> bool {
        match step {
            Step::Started => {
                let queued = self.phase == Phase::Queued;
                if queued {
                    self.phase = Phase::Live;
                }
                queued
            }
            Step::Repossess => {
                self.phase = Phase::Repossessing;
                false
            }
            Step::Pending(reason) => {
                self.phase = Phase::Pending;
                self.exit = None;
                // Its run was stopped: a card left mid-tool would show work nothing is doing.
                self.activity = ChildActivity::Waiting;
                self.error = Some(reason);
                true
            }
            Step::Respawn => {
                self.phase = Phase::Queued;
                self.rows.end_journaled = false;
                self.rows.admitted = std::time::Instant::now();
                (self.exit, self.error, self.replied, self.rows.elapsed_ms) =
                    (None, None, false, None);
                self.deadline_hit = false;
                // The lease was returned on the last incarnation's count and drawn again.
                (self.tool_use_count, self.cost) = (0, 0.0);
                self.spent = Billing::default();
                self.activity = ChildActivity::Waiting;
                true
            }
            Step::Resumed if self.exit.is_some() => {
                self.rows.end_journaled = false;
                self.rows.admitted = std::time::Instant::now();
                (self.exit, self.error, self.replied, self.rows.elapsed_ms) =
                    (None, None, false, None);
                self.deadline_hit = false;
                self.phase = Phase::Live;
                true
            }
            Step::Resumed => false,
            Step::Replied => !std::mem::replace(&mut self.replied, true),
            Step::Held(reason) => {
                self.error = Some(reason);
                true
            }
            // Invariant: a verdict is not an ending, so a live run keeps its absent exit: one
            // run publishes one ending, and no child declares itself out of its own grace.
            Step::Failed(text) => {
                self.error = Some(text);
                match self.exit {
                    None => self.phase = Phase::Failed,
                    Some(_) => self.exit = Some(red_check()),
                }
                true
            }
            Step::Exit(exit, _)
                if exit != ChildExit::Repossessed
                    && matches!(self.phase, Phase::Repossessing | Phase::Pending) =>
            {
                false
            }
            // A child that sent its own `failure` ends failed, whatever its last turn looked
            // like; its own words stay the cause.
            Step::Exit(ChildExit::Completed, _) if self.phase == Phase::Failed => {
                self.phase = Phase::Live;
                self.exit = Some(red_check());
                self.activity = ChildActivity::Waiting;
                true
            }
            Step::Exit(exit, error) => {
                self.phase = Phase::Live;
                self.exit = Some(exit);
                self.activity = ChildActivity::Waiting;
                let lease_ending = matches!(
                    exit,
                    ChildExit::Repossessed | ChildExit::Interrupted | ChildExit::Reaped
                );
                self.error = if lease_ending && self.error.as_deref() == Some(super::PARENT_CLOSED)
                {
                    self.error.clone()
                } else {
                    error
                };
                true
            }
            Step::Event(event) => self.fold(event),
        }
    }

    fn fold(&mut self, event: &AgentEvent) -> bool {
        match event {
            AgentEvent::ToolExecutionStart { .. } => {
                self.tool_use_count = self.tool_use_count.saturating_add(1);
                self.activity = ChildActivity::Executing;
            }
            AgentEvent::ToolExecutionEnd { .. }
            | AgentEvent::MessageStart {
                message: AgentMessage::Assistant { .. },
            } => self.activity = ChildActivity::Writing,
            AgentEvent::MessageEnd {
                message: AgentMessage::Assistant { usage, content, .. },
            } => {
                self.charge(usage);
                self.cost += usage.cost.total.as_f64().unwrap_or(0.0);
                self.activity = ChildActivity::Waiting;
                let text: String = yi_types::message::join_text(content, "\n");
                if !text.is_empty() {
                    self.answer_preview = Some(preview(&text, &self.session_name));
                }
            }
            _ => return false,
        }
        true
    }
}
