//! Bringing a Yi checkout's work into the project: the bar's button, the question it asks
//! first, and what the merge said. The host's own git checks again and merges.

use rune::{Cursor, El, col, row, text};
use yd_core::address::attach::AttachMsg;
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::drafts::{DraftMsg, Merge, MergeAsk};
use yd_core::reduce::step::commands::PROMPT;
use yd_core::tokens::Tokens;
use yd_ui::kit::button::{Button, button};
use yd_ui::theme::look::{META, colour};
use yd_ui::win::{Win, dispatch};

use super::change;

/// What "Ask it to commit" sends the agent.
const ASK_COMMIT: &str = "Please commit your changes with a short message, so I can merge them.";

/// `n` and the noun, which takes an `s` past one.
fn some(n: u64, noun: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{s}")
}

/// "Merge into main", for a thread that works in a Yi checkout.
pub fn button_of(tokens: &Tokens, key: &str, pane: PaneId, base: &str) -> El {
    let words = format!("Merge into {base}");
    button(tokens, Button::Plain, &words, None)
        .key(format!("{key}.merge"))
        .label(words)
        .on_press(move |win: &mut Win| tell(win, pane, MergeAsk::Look))
}

/// The host is asked, and what it says shows for the thread the pane shows.
fn tell(win: &mut Win, pane: PaneId, ask: MergeAsk) {
    let thread = win.hub.try_borrow().ok();
    let thread = thread.and_then(|hub| Some(yd_ui::shown::of_pane(&hub, pane)?.id.clone()));
    let Some(thread) = thread else { return };
    dispatch(win, Msg::Draft(DraftMsg::Merge(thread.clone(), ask)));
    change(win, pane, |s| s.merge = Some(thread));
}

/// Asks the shown thread to commit its work, which is what a merge takes. What is attached
/// waits for the person's own next prompt.
fn commit(win: &mut Win, pane: PaneId) {
    let (run, kept) = {
        let Ok(hub) = win.hub.try_borrow() else {
            return;
        };
        let Some(thread) = yd_ui::shown::of_pane(&hub, pane) else {
            return;
        };
        let Ok(address) = thread.address() else {
            return;
        };
        let run = Run {
            text: Some(ASK_COMMIT.to_owned()),
            ..Run::new(PROMPT).on(Target::Thing(address))
        };
        (run, hub.model.attached.things.clone())
    };
    dispatch(win, Msg::Attach(AttachMsg::Clear));
    dispatch(win, Msg::Command(Route::Wire, run));
    for thing in kept {
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    }
    change(win, pane, |s| s.merge = None);
}

/// Under the bar: the question, why no merge can be made, or what the merge said.
pub fn line(tokens: &Tokens, key: &str, pane: PaneId, merge: &Merge) -> El {
    let stands = merge.stands.as_ref();
    let plan = stands.and_then(|stands| stands.plan.as_ref());
    let words = match (&merge.said, merge.out, plan) {
        (Some(said), ..) => said.clone(),
        (None, Some(MergeAsk::Look), _) => "Looking…".to_owned(),
        (None, Some(MergeAsk::Go), _) => "Merging…".to_owned(),
        (None, Some(MergeAsk::Stop), _) => "Stopping…".to_owned(),
        (None, None, Some(plan)) => format!(
            "Merge {} into {} in {}? {}, {}. A local merge: nothing is pushed.",
            plan.branch,
            plan.base,
            plan.home,
            some(plan.commits, "commit"),
            some(plan.files, "file")
        ),
        (None, None, None) => "The merge may still have been made.".to_owned(),
    };
    let words = match merge.lost {
        true => format!("The connection was lost as it merged. {words}"),
        false => words,
    };
    let ask = format!("{key}.merge-ask");
    let press = |part: &str, words: &str, ink, go: fn(&mut Win, PaneId)| {
        text(words.to_owned())
            .key(format!("{ask}.{part}"))
            .font(META)
            .color(colour(ink))
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win| go(win, pane))
    };
    let close: fn(&mut Win, PaneId) = |win, pane| change(win, pane, |s| s.merge = None);
    let go: fn(&mut Win, PaneId) = |win, pane| tell(win, pane, MergeAsk::Go);
    let halt: fn(&mut Win, PaneId) = |win, pane| tell(win, pane, MergeAsk::Stop);
    let stop = || press("stop", "Stop", tokens.accent, halt);
    let buttons = match merge.out {
        Some(MergeAsk::Go) => vec![stop()],
        Some(_) => Vec::new(),
        None if merge.said.is_none() && plan.is_some() => vec![
            press("yes", "Merge", tokens.accent, go),
            press("no", "Cancel", tokens.dim, close),
        ],
        None => {
            let running = stands.is_some_and(|stands| stands.running).then(stop);
            let uncommitted = stands.is_some_and(|stands| stands.uncommitted);
            let commit =
                uncommitted.then(|| press("commit", "Ask it to commit", tokens.accent, commit));
            let ok = press("no", "OK", tokens.dim, close);
            running.into_iter().chain(commit).chain([ok]).collect()
        }
    };
    // Incident: a project path has no break in it and ran under the buttons beside it.
    let words = text(words).font(META).color(colour(tokens.dim));
    let buttons = row().gap(8.0).self_end().children(buttons);
    col()
        .key(ask.clone())
        .w_full()
        .gap(2.0)
        .px(8.0)
        .py(4.0)
        .child(words.wrap_anywhere().min_w(0.0).selectable(true))
        .child(buttons)
}
