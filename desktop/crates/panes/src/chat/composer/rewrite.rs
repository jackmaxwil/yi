//! The composer's rewrite control, as the terminal's (`crates/tui/src/rewrite.rs`): ⌘I picks
//! a length, Return has Yi rewrite the draft, Return sends it and Esc puts the typed words back.

use rune::{Cursor, El, Key, KeyEvent, el, row, text};
use yd_core::command::table::Route;
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{REWRITE, REWRITE_LENGTH};
use yd_core::reduce::step::rewrite::rewrite_text;
use yd_core::reduce::threads::{RewriteLength, Thread};
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::HIT;
use yd_ui::win::{Win, dispatch};

use super::slash::{Typed, read};
use crate::chat::messages::line;
use crate::chat::pane::shown;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Draft,
    Rewriting {
        original: String,
    },
    Proposed {
        original: String,
    },
    AsTyped {
        text: String,
        why: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Draft,
    Rewriting,
    Proposed,
    AsTyped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    Enter,
    Escape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    Send,
    Ask,
    Restore,
    Hold,
    Pass,
}

/// Invariant: every key the control answers is one row; a pair with no row is [`Effect::Pass`].
#[rustfmt::skip]
const TABLE: [(Kind, Event, Kind, Effect); 6] = [
    (Kind::Draft,     Event::Enter,  Kind::Rewriting, Effect::Ask),
    (Kind::Rewriting, Event::Enter,  Kind::Rewriting, Effect::Hold),
    (Kind::Rewriting, Event::Escape, Kind::AsTyped,   Effect::Restore),
    (Kind::Proposed,  Event::Enter,  Kind::Draft,     Effect::Send),
    (Kind::Proposed,  Event::Escape, Kind::AsTyped,   Effect::Restore),
    (Kind::AsTyped,   Event::Enter,  Kind::Draft,     Effect::Send),
];

const ORDER: [Option<RewriteLength>; 4] = [
    None,
    Some(RewriteLength::Short),
    Some(RewriteLength::Medium),
    Some(RewriteLength::Long),
];

fn label(position: Option<RewriteLength>) -> &'static str {
    match position {
        None => "off",
        Some(RewriteLength::Short) => "short",
        Some(RewriteLength::Medium) => "medium",
        Some(RewriteLength::Long) => "long",
    }
}

/// One pane's control: how far the draft is from typed to sent. The length lives on the thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Control {
    phase: Phase,
}

impl Control {
    fn cyclable(&self, held: &str) -> bool {
        self.kind(held) != Kind::Rewriting
    }

    fn position(thread: &Thread) -> Option<Option<RewriteLength>> {
        thread.rewrite_position()
    }

    fn next(now: Option<RewriteLength>) -> Option<RewriteLength> {
        let at = ORDER.iter().position(|slot| *slot == now);
        let next = at.map_or(0, |at| at.saturating_add(1) % ORDER.len());
        ORDER.get(next).copied().flatten()
    }

    /// Invariant: a phase speaks for the text it was made about; a box that no longer holds it
    /// (cleared, or the typed words edited) is a new draft.
    fn kind(&self, held: &str) -> Kind {
        match &self.phase {
            Phase::Draft => Kind::Draft,
            Phase::Rewriting { original } if original == held => Kind::Rewriting,
            Phase::Proposed { .. } if !held.trim().is_empty() => Kind::Proposed,
            Phase::AsTyped { text, .. } if text == held => Kind::AsTyped,
            Phase::Rewriting { .. } | Phase::Proposed { .. } | Phase::AsTyped { .. } => Kind::Draft,
        }
    }

    fn settle(&mut self, held: &str) {
        if self.kind(held) == Kind::Draft {
            self.phase = Phase::Draft;
        }
    }

    fn step(&mut self, event: Event, held: &str, eligible: bool, on: bool) -> Effect {
        self.settle(held);
        let from = self.kind(held);
        let Some((_, _, to, effect)) = (TABLE.iter()).find(|row| row.0 == from && row.1 == event)
        else {
            return Effect::Pass;
        };
        if from == Kind::Draft && !(eligible && on) {
            return Effect::Send;
        }
        if *effect == Effect::Hold {
            return Effect::Hold;
        }
        let original = match std::mem::take(&mut self.phase) {
            Phase::Rewriting { original } | Phase::Proposed { original } => original,
            Phase::Draft | Phase::AsTyped { .. } => held.to_owned(),
        };
        self.phase = match to {
            Kind::Draft => Phase::Draft,
            Kind::Rewriting => Phase::Rewriting { original },
            Kind::Proposed => Phase::Proposed { original },
            Kind::AsTyped => Phase::AsTyped {
                text: original,
                why: None,
            },
        };
        *effect
    }

    /// Takes the answer for the draft still being rewritten: the rewrite, or the reason none came.
    fn answer(&mut self, held: &str, outcome: Result<String, String>) -> Option<String> {
        self.settle(held);
        let Phase::Rewriting { original } = &self.phase else {
            return None;
        };
        let original = original.clone();
        match outcome {
            Ok(text) => {
                self.phase = Phase::Proposed { original };
                Some(text)
            }
            Err(why) => {
                let why = Some(why);
                self.phase = Phase::AsTyped {
                    text: original,
                    why,
                };
                None
            }
        }
    }
}

/// The composer draft, whether anything is attached, and the control's position; none without
/// a rewriter model.
fn context(win: &mut Win, pane: PaneId) -> Option<(String, bool, Option<RewriteLength>)> {
    let held = super::edit(win, pane).text.clone();
    let hub = win.hub.try_borrow().ok()?;
    let thread = shown(&hub, pane)?;
    let now = Control::position(thread)?;
    let attached = !hub.model.attached.things.is_empty();
    Some((held, attached, now))
}

fn control(win: &mut Win, pane: PaneId, f: impl FnOnce(&mut Control) -> Effect) -> Effect {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return Effect::Pass;
    };
    hub.panes
        .get_mut::<Control>(Some(pane))
        .map_or(Effect::Pass, f)
}

/// ⌘I, Return and Esc in a thread's composer; the keys of a draft being rewritten go nowhere.
/// Option-I types a dead key in a Mac text field, so the terminal's Alt-I is ⌘I here.
pub(super) fn key(win: &mut Win, pane: PaneId, event: &KeyEvent) -> bool {
    let Some((held, attached, now)) = context(win, pane) else {
        return false;
    };
    if event.is_command('i') {
        let locked = control(win, pane, |c| {
            if c.cyclable(&held) {
                Effect::Pass
            } else {
                Effect::Hold
            }
        });
        if locked != Effect::Hold {
            set_pick(win, pane, Control::next(now));
        }
        return true;
    }
    let pressed = match event.key {
        Key::Enter if !event.mods.shift => Event::Enter,
        Key::Escape => Event::Escape,
        _ => {
            let locked = control(win, pane, |c| match c.kind(&held) {
                Kind::Rewriting => Effect::Hold,
                Kind::Draft | Kind::Proposed | Kind::AsTyped => Effect::Pass,
            });
            return locked == Effect::Hold;
        }
    };
    let eligible = !held.trim().is_empty() && !attached && matches!(read(&held), Typed::Words(_));
    let effect = control(win, pane, |c| {
        c.step(pressed, &held, eligible, now.is_some())
    });
    match (effect, now) {
        (Effect::Ask, Some(length)) => {
            let words = Some(rewrite_text(length, &held));
            if let Some(run) = super::thread_run(win, pane, REWRITE, words) {
                dispatch(win, Msg::Command(Route::Wire, run));
            }
            true
        }
        (Effect::Restore, _) => {
            let typed = {
                let Ok(hub) = win.hub.try_borrow() else {
                    return true;
                };
                let kept = hub.panes.get::<Control>(Some(pane));
                match kept.map(|c| &c.phase) {
                    Some(Phase::AsTyped { text, .. }) => text.clone(),
                    _ => held,
                }
            };
            super::put(win, pane, typed);
            true
        }
        (Effect::Hold | Effect::Ask, _) => true,
        (Effect::Send | Effect::Pass, _) => false,
    }
}

/// Puts the rewrite in the box once Yi answers for the draft still waiting; drawn only then.
pub(super) fn arrived(
    key: &str,
    pane: PaneId,
    kept: Option<&Control>,
    thread: Option<&Thread>,
) -> Option<El> {
    let Some(Phase::Rewriting { original }) = kept.map(|c| &c.phase) else {
        return None;
    };
    let rewritten = thread?
        .rewritten
        .as_ref()
        .filter(|r| r.draft == *original)?;
    let outcome = rewritten.outcome.clone();
    let take = move |win: &mut Win, _: [f32; 4], _: &mut rune::Tx| {
        let held = super::edit(win, pane).text.clone();
        let text = {
            let Ok(mut hub) = win.hub.try_borrow_mut() else {
                return;
            };
            let kept = hub.panes.get_mut::<Control>(Some(pane));
            kept.and_then(|c| c.answer(&held, outcome.clone()))
        };
        if let Some(text) = text {
            super::put(win, pane, text);
        }
    };
    let key = format!("{key}.composer.rewritten");
    Some(el().key(key).size(0.0, 0.0).on_layout_tx(take))
}

/// The control's line under the box: the lengths to pick from, or where the draft is.
pub(super) fn marker(
    tokens: &Tokens,
    key: &str,
    pane: PaneId,
    kept: Option<&Control>,
    thread: Option<&Thread>,
    held: &str,
) -> Option<El> {
    let now = Control::position(thread?)?;
    let blank = Control::default();
    let kept = kept.unwrap_or(&blank);
    let dim = |words: String| text(words).font(META).color(colour(tokens.faint));
    let key = format!("{key}.composer.rewrite");
    let said = match (&kept.phase, kept.kind(held)) {
        (_, Kind::Rewriting) => "improving… · esc keeps your words".to_owned(),
        (_, Kind::Proposed) => "improved · enter sends · esc restores".to_owned(),
        (Phase::AsTyped { why: Some(why), .. }, Kind::AsTyped) => {
            format!(
                "no rewrite: {} · enter sends your draft as typed",
                line(why, 120)
            )
        }
        (_, Kind::AsTyped) => "as typed · enter sends".to_owned(),
        // A phone picks the length from the plus menu: an idle draft draws no line.
        (_, Kind::Draft) if HIT.of(tokens) > 0.0 => return None,
        (_, Kind::Draft) => {
            let slots: Vec<El> = ORDER
                .iter()
                .enumerate()
                .map(|(n, slot)| {
                    let picked = *slot == now;
                    let words = match picked {
                        true => format!("[{}]", label(*slot)),
                        false => label(*slot).to_owned(),
                    };
                    let ink = if picked { tokens.accent } else { tokens.faint };
                    let slot = *slot;
                    text(words)
                        .key(format!("{key}.{n}"))
                        .font(META)
                        .color(colour(ink))
                        .cursor(Cursor::Pointer)
                        .label(format!("Rewrite {}", label(slot)))
                        .on_press(move |win: &mut Win| pick(win, pane, slot))
                })
                .collect();
            let lead = dim("improve:".to_owned());
            // A finger's theme has no ⌘ to press: its lengths are tapped.
            let hint = (HIT.of(tokens) == 0.0).then(|| dim("⌘I".to_owned()));
            return Some(
                row()
                    .key(key)
                    .gap(6.0)
                    .children([lead])
                    .children(slots)
                    .children(hint),
            );
        }
    };
    Some(row().key(key).child(dim(said)))
}

/// The plus menu's Improve rows on a phone, `improve=<length>`, the length in use checked; none
/// without a rewriter model.
pub(super) fn items(thread: Option<&Thread>) -> Vec<rune::PopupItem> {
    let Some(position) = thread.and_then(Control::position) else {
        return Vec::new();
    };
    let now = position;
    let title = |slot| crate::logs::desc::capitalised(label(slot));
    let item = |slot| {
        let id = format!("improve={}", label(slot));
        rune::PopupItem::new(id, title(slot)).checked(slot == now)
    };
    ORDER.iter().map(|slot| item(*slot)).collect()
}

/// The length the plus menu's `improve=<length>` row picked.
pub(super) fn picked(win: &mut Win, pane: PaneId, id: &str) -> bool {
    let named = id.strip_prefix("improve=");
    let slot = ORDER.into_iter().find(|slot| named == Some(label(*slot)));
    slot.map(|slot| pick(win, pane, slot)).is_some()
}

fn pick(win: &mut Win, pane: PaneId, slot: Option<RewriteLength>) {
    set_pick(win, pane, slot);
}

/// Writes the pick on the thread (so a rebuilt pane keeps it) and tells the session a length.
fn set_pick(win: &mut Win, pane: PaneId, slot: Option<RewriteLength>) {
    let id = {
        let Ok(hub) = win.hub.try_borrow() else {
            return;
        };
        let Some(thread) = shown(&hub, pane) else {
            return;
        };
        if thread.rewriter.is_none() {
            return;
        }
        thread.id.clone()
    };
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        let Some(thread) = hub.model.wire.threads.get_mut(&id) else {
            return;
        };
        match slot {
            Some(length) => {
                thread.rewriter = Some(length);
                thread.rewrite_off = false;
            }
            None => thread.rewrite_off = true,
        }
    }
    if let Some(length) = slot {
        let words = Some(yd_core::reduce::step::rewrite::word(length).to_owned());
        if let Some(run) = super::thread_run(win, pane, REWRITE_LENGTH, words) {
            dispatch(win, Msg::Command(Route::Wire, run));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Control, Effect, Event, Kind};
    use yd_core::reduce::threads::RewriteLength;

    const START: Option<RewriteLength> = Some(RewriteLength::Medium);

    #[test]
    fn return_asks_then_sends_the_rewrite_and_esc_restores_the_typed_words() {
        let mut c = Control::default();
        assert_eq!(c.step(Event::Enter, "fix it", true, true), Effect::Ask);
        assert_eq!(c.step(Event::Enter, "fix it", true, true), Effect::Hold);
        assert_eq!(
            c.answer("fix it", Ok("Fix the test.".to_owned())),
            Some("Fix the test.".to_owned())
        );
        assert_eq!(c.kind("Fix the test."), Kind::Proposed);
        assert_eq!(
            c.step(Event::Escape, "Fix the test.", true, true),
            Effect::Restore
        );
        assert_eq!(c.kind("fix it"), Kind::AsTyped);
        assert_eq!(
            c.step(Event::Enter, "fix it", true, true),
            Effect::Send,
            "as typed sends"
        );
    }

    #[test]
    fn an_off_control_or_a_draft_it_cannot_take_sends_at_once() {
        let mut c = Control::default();
        assert_eq!(c.step(Event::Enter, "fix it", true, false), Effect::Send);
        assert_eq!(c.step(Event::Enter, "/goal x", false, true), Effect::Send);
        assert_eq!(c.step(Event::Escape, "fix it", true, true), Effect::Pass);
    }

    #[test]
    fn an_edit_or_a_refusal_leaves_the_rewrite_behind() {
        let mut c = Control::default();
        c.step(Event::Enter, "fix it", true, true);
        assert_eq!(
            c.kind("fix it now"),
            Kind::Draft,
            "edited, the answer is for nobody"
        );
        assert_eq!(c.answer("fix it now", Ok("x".to_owned())), None);
        c.step(Event::Enter, "fix it", true, true);
        assert_eq!(
            c.answer("fix it", Err("no rewriter model is configured".to_owned())),
            None
        );
        assert_eq!(c.kind("fix it"), Kind::AsTyped);
    }

    #[test]
    fn command_i_steps_off_short_medium_long_from_the_threads_start() {
        let mut c = Control::default();
        let mut seen = Vec::new();
        let mut now = START;
        for _ in 0..4 {
            now = Control::next(now);
            seen.push(now);
        }
        let want = [
            Some(RewriteLength::Long),
            None,
            Some(RewriteLength::Short),
            START,
        ];
        assert_eq!(seen, want);
        c.step(Event::Enter, "fix it", true, true);
        assert!(!c.cyclable("fix it"), "fixed while a rewrite runs");
        assert!(!c.cyclable("fix it"), "fixed while a rewrite runs");
    }
}
