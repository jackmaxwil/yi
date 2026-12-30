//! The root's limits: `--deadline` as one clock the environment line, the tool cancel and the
//! stop all read, the turn cap, and `--tokens`, a child's token lease ruled for the root.

use std::sync::Arc;
use std::time::{Duration, Instant};

use yi_types::event::{AgentEvent, RunEnd};
use yi_types::message::{AgentMessage, Content, StopReason};

/// The longest request measured ran about 170 s; one started inside the margin must finish.
const STOP_MARGIN: Duration = Duration::from_secs(240);
const RESERVE_FLOOR: Duration = Duration::from_secs(20);
const RESERVE_CAP: Duration = Duration::from_secs(90);
const LAST_WORD_CAP: Duration = Duration::from_secs(90);
const LAST_WORD_FLOOR: Duration = Duration::from_secs(30);
const SHUTDOWN: Duration = Duration::from_secs(10);

pub(crate) type RunEnds = Arc<dyn Fn() -> Option<Instant> + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Deadline {
    pub(crate) started: Instant,
    pub(crate) total: Duration,
    pub(crate) child: bool,
}

impl Deadline {
    pub(super) fn new(total: Duration) -> Self {
        Self {
            started: Instant::now(),
            total,
            child: false,
        }
    }

    pub(super) fn new_child(total: Duration) -> Self {
        Self {
            child: true,
            ..Self::new(total)
        }
    }

    pub(crate) fn ends(self) -> Option<Instant> {
        self.started.checked_add(self.total)
    }

    pub(super) fn passed(self, margin: Duration) -> bool {
        self.started.elapsed().saturating_add(margin) >= self.total
    }

    /// No turn starts in the last `STOP_MARGIN`, or a quarter of a short budget; a child's last
    /// word cuts a running reply, so it keeps back only that word's time.
    pub(crate) fn winding_down(self) -> bool {
        if self.child {
            return self.passed(Self::child_reserve(self.total));
        }
        self.passed(STOP_MARGIN.min(self.total / 4))
    }

    pub(super) fn child_reserve(total: Duration) -> Duration {
        let cap = (total / 8).max(RESERVE_FLOOR).min(RESERVE_CAP);
        cap.saturating_add(SHUTDOWN.min(total / 16)).min(total / 2)
    }

    /// Incident: a grace sized off quick tool-call turns cut the last word 5 s into its answer.
    pub(super) fn last_word_due(self, longest_answer: Option<Duration>) -> bool {
        if self.child {
            return self.passed(Self::child_reserve(self.total));
        }
        let cap = LAST_WORD_CAP.min(self.total / 8);
        let answer = longest_answer.map_or(cap, |turn| turn.max(LAST_WORD_FLOOR.min(cap)).min(cap));
        self.passed(answer.saturating_add(SHUTDOWN.min(self.total / 16)))
    }

    pub(super) fn extend(&mut self, by: Duration) {
        self.total = self.total.saturating_add(by);
    }
}

/// One reply as its run left it. Invariant: it carries its run's number, so a run that ends with
/// no reply of its own never reads as the run before it.
#[derive(Clone)]
pub(crate) struct LastReply {
    run: u64,
    pub(crate) stop: StopReason,
    pub(crate) error: Option<String>,
    pub(crate) cut: bool,
}

#[derive(Default)]
pub(super) struct RunClock {
    turn: Option<Instant>,
    longest_answer: Option<Duration>,
    last: Option<LastReply>,
    bill: Option<Arc<crate::subagent::AttributeFn>>,
}

impl super::Shared {
    pub(super) fn last_word_due(&self) -> bool {
        let longest = (self.turn_time.lock().ok()).and_then(|clock| clock.longest_answer);
        let clock = self.deadline.lock().ok().and_then(|slot| *slot);
        clock.is_some_and(|clock| clock.last_word_due(longest))
    }

    pub(super) fn past_last_word(&self) -> bool {
        self.winding_down() || self.last_word_due()
    }

    pub(super) fn time_turn(&self, event: &AgentEvent) {
        match event {
            AgentEvent::TurnStart => {
                if let Ok(mut clock) = self.turn_time.lock() {
                    clock.turn = Some(Instant::now());
                }
            }
            AgentEvent::MessageEnd { message } => self.heard(message),
            AgentEvent::AgentEnd {
                reason: Some(RunEnd::Length),
                ..
            } => {
                if let Ok(mut clock) = self.turn_time.lock()
                    && let Some(last) = &mut clock.last
                {
                    last.cut = true;
                }
            }
            _ => {}
        }
    }

    fn heard(&self, message: &AgentMessage) {
        let AgentMessage::Assistant {
            content,
            usage,
            stop_reason,
            error_message,
            ..
        } = message
        else {
            return;
        };
        let bill = {
            let Ok(mut clock) = self.turn_time.lock() else {
                return;
            };
            let answer = (content.iter()).any(|block| matches!(block, Content::Text { .. }));
            if let Some(started) = clock.turn.take().filter(|_| answer) {
                clock.longest_answer = clock.longest_answer.max(Some(started.elapsed()));
            }
            clock.last = Some(LastReply {
                run: self.runs.load(std::sync::atomic::Ordering::SeqCst),
                stop: stop_reason.clone(),
                error: error_message.clone(),
                cut: false,
            });
            clock.bill.clone()
        };
        // Invariant: a dropped reply's unknown usage is billed once, by the settlement that
        // measures it; one that reported nothing has nothing to bill.
        let broken = matches!(stop_reason, StopReason::Error | StopReason::Aborted);
        if let Some(bill) = bill.filter(|_| !broken || (!usage.unknown && usage.total_tokens > 0)) {
            bill(usage);
        }
    }

    pub(super) fn bills_to(&self) -> Option<Arc<crate::subagent::AttributeFn>> {
        self.turn_time.lock().ok()?.bill.clone()
    }

    /// The loop's check at its message boundary: out of clock, or cancelled by the parent.
    pub(super) fn winding_down(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
            || self
                .deadline
                .lock()
                .ok()
                .and_then(|slot| *slot)
                .is_some_and(|clock| clock.winding_down())
    }
}

impl super::Shared {
    /// Whether a settling run owes the queued user steers a turn: it ended undisturbed, or an
    /// [`super::AgentSession::interrupt_to_send`] stopped it. Takes the interrupt's ask.
    pub(super) fn steers_owed(&self, ended_clean: bool) -> bool {
        self.resume.swap(false, std::sync::atomic::Ordering::SeqCst)
            || (ended_clean && !self.signal.is_fired())
    }

    /// Invariant: a run start whose reset erased an interrupt erases its ask to start the steers.
    pub(super) fn reset_signal(&self, admitted_epoch: u64) {
        if self.signal.reset_if_epoch(admitted_epoch) {
            self.resume
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl super::Shared {
    /// Invariant: a crossing reply's tool calls never run, but a finished answer is kept; the
    /// next request, in this run or a later one, is never sent.
    pub(super) fn lease_event(&self, event: &AgentEvent) {
        match event {
            AgentEvent::MessageEnd {
                message: AgentMessage::Assistant { usage, content, .. },
            } => {
                let crossed = self.lease.lock().is_ok_and(|mut lease| {
                    let cap = lease.0;
                    lease.1.charge(usage.fresh(), cap)
                });
                let calls = (content.iter()).any(|block| matches!(block, Content::ToolCall { .. }));
                if crossed && calls {
                    self.hold_spent_lease();
                }
            }
            AgentEvent::TurnStart => self.hold_spent_lease(),
            _ => {}
        }
    }

    pub(super) fn hold_spent_lease(&self) {
        if let Ok(mut lease) = self.lease.lock()
            && lease.1.crossed
        {
            lease.2 = true;
            self.signal.fire();
        }
    }
}

impl super::AgentSession {
    pub(crate) fn set_deadline(&self, total: Duration) {
        if let Ok(mut slot) = self.shared.deadline.lock() {
            slot.get_or_insert_with(|| Deadline::new(total));
        }
    }

    pub(crate) fn set_child_deadline(&self, total: Duration) {
        if let Ok(mut slot) = self.shared.deadline.lock() {
            let clock = slot.get_or_insert_with(|| Deadline::new_child(total));
            clock.child = true;
            clock.total = total;
        }
    }

    pub(crate) fn extend_deadline(&self, by: Duration) -> Result<(), String> {
        let mut slot = self
            .shared
            .deadline
            .lock()
            .map_err(|_| "deadline state poisoned".to_owned())?;
        let Some(clock) = slot.as_mut() else {
            return Err("the child has no deadline to extend".to_owned());
        };
        clock.extend(by);
        Ok(())
    }

    pub(crate) fn past_last_word(&self) -> bool {
        self.shared.past_last_word()
    }

    pub(crate) fn bill_into(&self, parent: Arc<crate::subagent::AttributeFn>) {
        if let Ok(mut clock) = self.shared.turn_time.lock() {
            clock.bill = Some(parent);
        }
    }

    /// A reply another host's worker made for this session, whose own loop never ran it.
    pub(crate) fn heard(&self, message: &AgentMessage) {
        self.shared.heard(message);
    }

    pub(crate) fn last_reply(&self) -> Option<LastReply> {
        let settled = self.runs().1;
        let last = self.shared.turn_time.lock().ok()?.last.clone();
        last.filter(|last| last.run >= settled)
    }

    pub fn set_turn_cap(&self, turns: u32) {
        self.restore_turn_cap(Some(turns));
    }

    pub(crate) fn turn_cap(&self) -> Option<u32> {
        self.shared.turn_cap.lock().ok().and_then(|cap| *cap)
    }

    pub(crate) fn restore_turn_cap(&self, turns: Option<u32>) {
        *self
            .shared
            .turn_cap
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = turns;
    }

    pub fn set_token_lease(&self, tokens: yi_types::plan::doc::TokenBudget) {
        if let Ok(mut lease) = self.shared.lease.lock() {
            lease.0 = Some(tokens.0);
        }
    }

    /// What a reopened session's stored replies already spent under the limit it restored.
    pub fn charge_token_lease(&self, fresh: u64) {
        if let Ok(mut lease) = self.shared.lease.lock() {
            let cap = lease.0;
            lease.1.charge(fresh, cap);
        }
    }

    pub fn lease_spent(&self) -> Option<yi_types::plan::doc::TokenBudget> {
        let lease = self.shared.lease.lock().ok()?;
        let spent = lease.0.filter(|_| lease.2);
        spent.map(yi_types::plan::doc::TokenBudget)
    }

    /// A `cancel` from the parent: the turn in flight settles and no request follows it.
    pub(crate) fn cancel(&self) {
        let flag = &self.shared.cancelled;
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Invariant: cancelled before the abort, so the aborted run's settle starts no queued prompt.
    pub fn stop(&self) {
        self.cancel();
        self.abort();
    }

    /// Why the transcript stopped taking entries; every run after that ends at its first save.
    pub(crate) fn save_failure(&self) -> Option<String> {
        self.shared.save_failure.lock().ok()?.clone()
    }

    /// Invariant: a stop holds until its owner asks for more, so only a follow-up lifts one.
    pub(crate) fn uncancel(&self) {
        let flag = &self.shared.cancelled;
        flag.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.shared
            .cancelled
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_ai::faux::{faux_assistant_message, faux_text, faux_thinking, faux_tool_call};

    fn begun(ago: u64, total: u64) -> Deadline {
        Deadline {
            started: Instant::now()
                .checked_sub(Duration::from_secs(ago))
                .unwrap(),
            total: Duration::from_secs(total),
            child: false,
        }
    }

    fn begun_child(ago: u64, total: u64) -> Deadline {
        Deadline {
            child: true,
            ..begun(ago, total)
        }
    }

    /// A flat 240 s margin is a 120 s fixture's whole budget: one turn per run.
    #[test]
    fn the_stop_margin_is_four_minutes_or_a_quarter_of_the_budget() {
        assert!(!begun(80, 120).winding_down());
        assert!(begun(91, 120).winding_down());
        assert!(!begun(750, 1000).winding_down());
        assert!(begun(761, 1000).winding_down());
        assert!(!begun(761, 1000).passed(Duration::ZERO));
    }

    /// Incident: a child given 1800 s was told its time was up at 1565 s, four minutes early.
    #[test]
    fn a_child_works_until_its_last_word_is_due() {
        assert!(!begun_child(1690, 1800).winding_down());
        assert!(begun_child(1701, 1800).winding_down());
        assert!(!begun_child(92, 120).winding_down() && begun_child(93, 120).winding_down());
    }

    /// Dies with the last word started at the deadline itself: `yi ask`'s caller killed the
    /// run as the tool-free turn began, so the answer and the lane release were lost.
    #[test]
    fn the_last_word_reserves_the_scaled_floor_and_cap() {
        let quick = Some(Duration::from_secs(2));
        assert!(!begun_child(357, 420).last_word_due(quick));
        assert!(begun_child(358, 420).last_word_due(quick));
        let long = Some(Duration::from_secs(45));
        assert!(
            !begun_child(899, 1000).last_word_due(long)
                && begun_child(901, 1000).last_word_due(long)
        );
        assert!(
            begun_child(901, 1000).last_word_due(None),
            "unmeasured reserves the 100 s cap and shutdown"
        );
        assert!(!begun_child(899, 1000).last_word_due(None));
        assert!(
            begun_child(93, 120).last_word_due(quick),
            "a short budget floors the reserve at 20 s plus its shutdown"
        );
        assert!(!begun_child(92, 120).last_word_due(quick));
        assert!(
            !begun_child(14, 30).last_word_due(quick) && begun_child(15, 30).last_word_due(quick)
        );
        assert!(
            !begun_child(36, 60).last_word_due(quick) && begun_child(37, 60).last_word_due(quick)
        );
        assert!(
            !begun_child(799, 900).last_word_due(quick)
                && begun_child(801, 900).last_word_due(quick)
        );
    }

    #[test]
    fn the_root_deadline_keeps_the_measured_last_word_reserve() {
        let quick = Some(Duration::from_secs(2));
        assert!(!begun(379, 420).last_word_due(quick));
        assert!(begun(381, 420).last_word_due(quick));
        let long = Some(Duration::from_secs(45));
        assert!(!begun(944, 1000).last_word_due(long) && begun(946, 1000).last_word_due(long));
        assert!(!begun(899, 1000).last_word_due(None));
        assert!(begun(901, 1000).last_word_due(None));
        assert!(!begun(97, 120).last_word_due(quick));
        assert!(begun(98, 120).last_word_due(quick));
    }

    /// A faux session whose clock began `ago` of `total` seconds back, its model paced.
    fn late_session(script: Vec<AgentMessage>, ago: u64, total: u64) -> super::super::AgentSession {
        let provider = std::sync::Arc::new(crate::provider::ProviderStream::new(None));
        provider.queue_faux(script);
        if let Ok(mut pace) = provider.faux_pace.lock() {
            *pace = Some(Duration::from_millis(500));
        }
        let config = super::super::SessionConfig {
            system_prompt: "sys".to_owned(),
            model: yi_ai::faux::faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        };
        let mut session = super::super::AgentSession::new(config, provider);
        session.use_tools(yi_tools::builtin_tools(), std::env::temp_dir(), None);
        if let Ok(mut slot) = session.shared.deadline.lock() {
            *slot = Some(begun(ago, total));
        }
        session
    }

    fn texts(session: &super::super::AgentSession) -> Vec<(StopReason, String)> {
        let assistant = |message: &AgentMessage| match message {
            AgentMessage::Assistant { stop_reason, .. } => {
                Some((stop_reason.clone(), message.plain_text()))
            }
            _ => None,
        };
        session.messages().iter().filter_map(assistant).collect()
    }

    /// Dies with the last word cut 5 s into its answer (the final confirmation's r2 steer): a
    /// grace measured off quick tool-call turns left it 10 s, and `yi ask` took those too.
    #[tokio::test]
    async fn a_last_word_that_streams_for_twenty_seconds_lands_inside_the_deadline()
    -> Result<(), Box<dyn std::error::Error>> {
        let args = serde_json::json!({"command": "sleep 1000"});
        let call = faux_tool_call("c1", "bash", args.as_object().cloned().unwrap_or_default());
        let answer = "a sixteen chars.".repeat(40);
        let script = vec![
            faux_assistant_message(vec![call], StopReason::ToolUse),
            faux_assistant_message(vec![faux_text(&answer)], StopReason::Stop),
        ];
        // Four seconds ahead of its last word, due at 358 s: room to start the call it cuts.
        let session = late_session(script, 354, 420);
        session.prompt("go")?;
        session.wait_idle().await;
        let ended = session
            .deadline()
            .map(|clock| clock.started.elapsed())
            .unwrap_or_default();
        assert!(
            ended < Duration::from_secs(410),
            "the answer ended at {ended:?}, past 410 s"
        );
        assert_eq!(texts(&session).last(), Some(&(StopReason::Stop, answer)));
        Ok(())
    }

    /// Dies with a model call left streaming when the last word was due (r2 fanout: 273 s of
    /// reasoning, then aborted with no output): the stream is cut and the last word follows.
    #[tokio::test]
    async fn a_stream_still_running_when_the_last_word_is_due_is_cut_for_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let endless = "thinking on. ".repeat(100_000);
        let script = vec![
            faux_assistant_message(vec![faux_thinking(&endless)], StopReason::Stop),
            faux_assistant_message(vec![faux_text("the last word")], StopReason::Stop),
        ];
        let session = late_session(script, 1_000, 1_100);
        session.prompt("go")?;
        let ran = tokio::time::timeout(Duration::from_secs(30), session.wait_idle()).await;
        assert!(ran.is_ok(), "the endless stream was never cut");
        let said = texts(&session);
        assert_eq!(
            said.first().map(|(stop, _)| stop.clone()),
            Some(StopReason::Aborted),
            "{said:?}"
        );
        assert_eq!(
            said.last(),
            Some(&(StopReason::Stop, "the last word".to_owned()))
        );
        Ok(())
    }
}
