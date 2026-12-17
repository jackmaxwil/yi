use std::sync::Arc;

use yi_loop::LoopConfig;

use super::{LAST_WORD, Shared, TURN_CAP_WORD};

pub(super) fn wire_last_word(
    config: &mut LoopConfig,
    shared: &Arc<Shared>,
    permission: Option<Arc<crate::permission::PermissionBroker>>,
) {
    // Not the interrupt: the turn in flight ends and settles, and no request follows.
    let stop = Arc::clone(shared);
    let refused = permission.clone();
    let capped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let capped_word = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (turns, cap_hit) = (std::sync::atomic::AtomicU32::new(0), Arc::clone(&capped));
    let cap = shared.turn_cap.lock().ok().and_then(|cap| *cap);
    config.should_stop_after_turn = Some(Box::new(move |_| {
        let taken = turns
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .saturating_add(1);
        let at_cap = cap.is_some_and(|cap| taken >= cap.saturating_sub(1));
        cap_hit.store(at_cap, std::sync::atomic::Ordering::SeqCst);
        let refused = refused
            .as_ref()
            .is_some_and(|broker| broker.refusal_limit_reached());
        stop.winding_down() || stop.last_word_due() || at_cap || refused
    }));
    // Incident: the wind-down ended three confirmation runs on a tool call, with no answer.
    let clock = Arc::clone(shared);
    let refused_word = permission.clone();
    let word_flag = Arc::clone(&capped_word);
    config.last_word = Some(Box::new(move |_| {
        let cancelled = clock.cancelled.load(std::sync::atomic::Ordering::SeqCst);
        let out_of_time = clock
            .deadline
            .lock()
            .ok()
            .and_then(|slot| *slot)
            .is_some_and(|at| at.winding_down());
        let out_of_time = out_of_time || clock.last_word_due();
        let refused = refused_word
            .as_ref()
            .is_some_and(|broker| broker.refusal_limit_reached());
        let capped_now = capped.load(std::sync::atomic::Ordering::SeqCst) && !out_of_time;
        let (source, word) = match (cancelled, capped_now, out_of_time, refused) {
            (true, _, _, _) | (false, false, false, false) => return None,
            (false, true, _, _) => (yi_types::message::HostSource::Deadline, TURN_CAP_WORD),
            (false, false, true, _) => (yi_types::message::HostSource::Deadline, LAST_WORD),
            (false, false, false, true) => (
                yi_types::message::HostSource::Notice,
                "[permissions] Three consecutive policy refusals: no more tool calls. Give the final answer now with the outstanding operator remedy.",
            ),
        };
        word_flag.store(capped_now, std::sync::atomic::Ordering::SeqCst);
        super::super::answer::last_word(&clock);
        Some(super::super::host_text(source, word))
    }));
    let due = Arc::clone(shared);
    config.last_word_due = Some(Box::new(move || {
        due.last_word_due()
            || permission
                .as_ref()
                .is_some_and(|broker| broker.refusal_limit_reached())
    }));
    let said_capped = Arc::clone(&capped_word);
    config.last_word_capped = Some(Box::new(move || {
        said_capped.load(std::sync::atomic::Ordering::SeqCst)
    }));
}
