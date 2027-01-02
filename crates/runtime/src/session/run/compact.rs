use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use super::{RunParts, Status, dispatch_ext, hooks, store_of};
use crate::compaction::{Closing, CompactError, CompactOutcome, Compacted, Moment};

/// Invariant: the session reads as running until this drops, so a message sent meanwhile waits
/// in the queue, and the drop starts it.
struct Reserved(RunParts);

impl Drop for Reserved {
    fn drop(&mut self) {
        super::end_compaction(&self.0);
    }
}

fn reserve(parts: &RunParts) -> Option<Reserved> {
    let mut status = parts.shared.status.lock().ok()?;
    if *status == Status::Running {
        return None;
    }
    *status = Status::Running;
    Some(Reserved(parts.clone()))
}

/// Compacts an idle session: when asked to, or at [`Moment::Answered`] when that is due.
pub(in crate::session) async fn compact(
    parts: &RunParts,
    system: String,
    moment: Moment,
) -> Result<CompactOutcome, CompactError> {
    let Some(compactor) = &parts.compactor else {
        return Ok(CompactOutcome::NotApplied);
    };
    let Some(_run) = reserve(parts) else {
        return Ok(CompactOutcome::NotApplied);
    };
    let shared = &parts.shared;
    if moment == Moment::Working {
        // What was stopped before this was asked for is over.
        let _stopped_meanwhile = shared.signal.reset_if_epoch(shared.signal.epoch());
    }
    let messages = (shared.messages.lock()).map_or_else(|_| Vec::new(), |held| held.clone());
    let store = store_of(shared);
    let (model, effort) = hooks::settings_of(shared);
    let request = super::loop_request(shared, system, effort);
    let tokens = compactor.status(&messages, &model).tokens;
    let _wait = Closing::compaction(hooks::wait_hook(shared), tokens);
    let request = (
        &request,
        parts.provider.as_ref(),
        store.as_ref(),
        &*shared.signal,
    );
    match (compactor.compact_at(moment, &messages, &model, request)).await {
        Ok(Compacted::Applied(replaced)) => {
            if let Ok(mut slot) = shared.messages.lock() {
                *slot = replaced.messages;
            }
            if let Some(elision) = replaced.elision {
                super::queue_compaction_notice(parts, &elision.to_string());
            }
            dispatch_ext(shared, &crate::ext::Event::Compacted);
            if let Some(hook) = &parts.on_compacted {
                hook();
            }
            Ok(replaced
                .elision
                .map_or(CompactOutcome::Summarized, CompactOutcome::Elided))
        }
        Ok(compacted) => Ok(compacted.outcome()),
        Err(error @ CompactError::Stopped) => Err(error),
        Err(error) => {
            super::failed_compaction(parts, &error);
            Err(error)
        }
    }
}

/// The run that just ended left nothing to do: compact now, before the next message, if the
/// answer left the window past its limit.
pub(super) async fn after_answer(parts: &RunParts) {
    let shared = &parts.shared;
    let answered = matches!(
        &*super::super::answer::state(shared),
        super::super::answer::Answering::Answered
    );
    let stopped = shared.signal.is_fired()
        || shared.winding_down()
        || *shared.retired.borrow()
        || [&shared.held, &shared.paused]
            .into_iter()
            .any(|flag| flag.load(SeqCst));
    if !answered || stopped {
        return;
    }
    let (model, _) = hooks::settings_of(shared);
    let due = parts.compactor.as_ref().is_some_and(|compactor| {
        (shared.messages.lock()).is_ok_and(|messages| compactor.answer_due(&messages, &model))
    });
    let at_rest = (shared.at_rest.lock().ok()).and_then(|slot| slot.as_ref().map(Arc::clone));
    if due && at_rest.is_some_and(|at_rest| at_rest()) {
        let _failure_is_a_queued_notice =
            compact(parts, (parts.system_prompt)(), Moment::Answered).await;
    }
}
