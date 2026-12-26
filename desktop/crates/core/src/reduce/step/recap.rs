//! Where the work stands, said under the last answer (`_yi/recap`): asked for by `/recap`, on
//! return to a thread, or after a quiet spell, and read back from the stored record.

use serde_json::Value;
use yi_types::recap::{AcpRecapResult, RecapRecord};

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::Wire;
use crate::reduce::threads::{Run, Thread};
use crate::wire::frame::Refusal;
use crate::wire::request::{self, Request};
use crate::wire::shapes::AcpStopReason;

/// How long a thread on screen stays quiet after a turn before a recap is asked for: the
/// terminal's five minutes. Writing in its composer calls it off.
pub const QUIET: Millis = Millis(300_000);

/// What the terminal says when nothing happened since the person's last message.
const NOTHING: &str = "nothing to recap: no work since your last message";

/// The newest recap. Drawn under the turn it follows, so a later turn hides it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Recap {
    pub at: Millis,
    pub summary: String,
    pub next: Option<String>,
}

impl Recap {
    pub(crate) fn stored(data: Value, at: Millis) -> Option<Self> {
        let RecapRecord { summary, next, .. } = serde_json::from_value(data).ok()?;
        Some(Self { at, summary, next })
    }
}

impl Thread {
    /// The recap to draw under a turn that began at `since`.
    pub fn recapped(&self, since: Millis) -> Option<&Recap> {
        self.recap.as_ref().filter(|recap| recap.at >= since)
    }
}

impl Wire {
    /// A live turn just ended: only one that ended by itself is worth a recap.
    pub(crate) fn quiet(&mut self, id: &ThreadId, was: &Run, at: Millis) {
        let ran = matches!(was, Run::Running | Run::NeedsYou);
        let thread = self.thread(id);
        let stop = Some(AcpStopReason::EndTurn);
        let ends = ran && thread.sync.live() && thread.state == Run::Idle { stop };
        thread.recap_due = ends.then(|| Millis(at.0.saturating_add(QUIET.0)));
    }

    pub(crate) fn recap_due(&mut self, at: Millis, out: &mut Vec<Request>) {
        let mut due = Vec::new();
        for thread in self.threads.values_mut() {
            if thread.recap_due.is_some_and(|when| when <= at) {
                thread.recap_due = None;
                if thread.views > 0 {
                    due.push(thread.id.clone());
                }
            }
        }
        for id in due.iter().filter(|id| !self.busy(id)).collect::<Vec<_>>() {
            self.ask_recap(id, true, at, out);
        }
    }

    pub(crate) fn ask_recap(
        &mut self,
        id: &ThreadId,
        auto: bool,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        self.thread(id).recap_due = None;
        self.call(request::RECAP, request::recap(id, auto), at, out);
    }

    /// `_yi/recap`'s answer. Only a typed `/recap` is told why there is none.
    pub(crate) fn recapped(&mut self, id: &ThreadId, auto: bool, result: Value, at: Millis) {
        let result = serde_json::from_value::<AcpRecapResult>(result).ok();
        let Some(result) = result else {
            return;
        };
        let thread = self.thread(id);
        match (result.text, result.reason) {
            (Some(summary), _) => {
                let next = result.next;
                thread.recap = Some(Recap { at, summary, next });
            }
            (None, Some(why)) if !auto => thread.answer(at, format!("no recap: {why}")),
            (None, None) if !auto => thread.answer(at, NOTHING.to_owned()),
            (None, _) => {}
        }
    }

    pub(crate) fn unrecapped(&mut self, id: &ThreadId, auto: bool, why: &Refusal, at: Millis) {
        if !auto {
            self.thread(id).answer(at, format!("no recap: {why}"));
        }
    }
}
