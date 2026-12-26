//! Going back to an earlier point and forking from one: what a message's rows, the reading
//! strip and the session tree ask of the server, and what the pane says of its answer.

use rune::{Cursor, El, Tx, row, text};
use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::{CommandId, PaneId, ThreadId, WindowId};
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{FORK, REWIND, message_address};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_core::wire::request::RequestId;
use yd_ui::grid_view::view::narrow;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::{HIT, line_hit, touch};
use yd_ui::win::{Hub, Win, dispatch};

use crate::chat::pane::shown;

/// The point the pane offers to go back to, and whether the files going too waits on one more
/// press.
#[derive(Default)]
struct Back(Option<(Address, bool)>);

/// What the panes asked of the server and have no answer to: the window, the pane, the request,
/// what to say if it is refused, and for a fork the session it is of.
#[derive(Default)]
struct Owed(Vec<(WindowId, PaneId, RequestId, &'static str, Option<ThreadId>)>);

fn keep(win: &mut Win, pane: PaneId, to: Option<(Address, bool)>) -> bool {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let back = hub.panes.get_mut::<Back>(Some(pane));
    back.is_some_and(|back| std::mem::replace(&mut back.0, to).is_some())
}

/// Offers to go back to before the message at `at` of the pane's thread, or says why it cannot:
/// an answer goes with the prompt it answers, whose words come back to the box.
pub(crate) fn offer(win: &mut Win, pane: PaneId, at: usize) {
    let read = {
        let Ok(hub) = win.hub.try_borrow() else {
            return;
        };
        let Some(thread) = shown(&hub, pane) else {
            return;
        };
        let upto = thread.transcript.messages.iter().take(at.saturating_add(1));
        let prompt = upto.rev().find(|message| message.opens_turn());
        match prompt.and_then(|message| message.entry.as_ref()) {
            _ if hub.model.wire.busy(&thread.id) => Err(BUSY),
            None => Err("This turn is not saved yet"),
            Some(entry) => message_address(&thread.id, entry).map_err(|_| "This turn has no name"),
        }
    };
    match read {
        Ok(address) => {
            super::note(win, pane, None);
            keep(win, pane, Some((address, false)));
        }
        Err(why) => super::note(win, pane, Some(why.to_owned())),
    }
}

/// What a refused go back says, before why.
pub(super) const LEFT: &str = "Yi could not go back to that message";

/// Why nothing goes back while a turn runs.
const BUSY: &str = "Wait for the turn to end, then go back";

fn aimed(command: CommandId, to: Address, how: Option<&str>) -> Run {
    Run {
        command,
        target: Target::Thing(to),
        text: how.map(str::to_owned),
    }
}

/// Runs `run` on the wire; a refusal is [`tick`]'s to say, after `unless`, over the box of
/// `pane`. A fork shows there if the pane still shows the session `of`.
pub(super) fn send(
    win: &mut Win,
    pane: PaneId,
    run: Run,
    unless: &'static str,
    of: Option<ThreadId>,
) {
    let window = win.window;
    let ticket = match win.hub.try_borrow() {
        Ok(hub) => hub.model.wire.ticket(),
        Err(_) => return,
    };
    dispatch(win, Msg::Command(Route::Wire, run));
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    // A command settled here asked the server nothing.
    if hub.model.wire.waits(&ticket)
        && let Some(owed) = hub.panes.get_mut::<Owed>(None)
    {
        owed.0.push((window, pane, ticket, unless, of));
    }
}

/// Takes the pane's thread back to `to`, an entry's address; with `files` the files go back to
/// how they were at it too. A running turn is not cut short: the box says to wait.
pub(crate) fn go(win: &mut Win, pane: PaneId, to: Address, files: bool) {
    keep(win, pane, None);
    let busy =
        win.hub.try_borrow().ok().is_some_and(|hub| {
            shown(&hub, pane).is_some_and(|thread| hub.model.wire.busy(&thread.id))
        });
    super::note(win, pane, busy.then(|| BUSY.to_owned()));
    if !busy {
        let run = aimed(REWIND, to, files.then_some("files"));
        send(win, pane, run, LEFT, None);
    }
}

/// Opens a new session from `to`: from before a prompt, whose words it holds in its box, or `at`
/// an answer. The session it is of stays as it is.
pub(crate) fn fork(win: &mut Win, pane: PaneId, to: Address, at: bool) {
    super::note(win, pane, None);
    let of = win.hub.try_borrow().ok();
    let of = of.and_then(|hub| shown(&hub, pane).map(|thread| thread.id.clone()));
    let run = aimed(FORK, to, at.then_some("at"));
    send(win, pane, run, "Yi could not fork from that message", of);
}

/// Leaves the offer unanswered; false when there is none.
pub(super) fn cancel(win: &mut Win, pane: PaneId) -> bool {
    keep(win, pane, None)
}

/// Shows each fork the server made, and says over the box what it refused. True when one of this
/// window's was answered.
pub(crate) fn tick(win: &mut Win) -> bool {
    let window = win.window;
    let mut over = Vec::new();
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        let Hub { model, panes, .. } = &mut *hub;
        if let Some(owed) = panes.get_mut::<Owed>(None) {
            owed.0.retain(|(at, pane, ticket, unless, of)| {
                let done = *at == window && !model.wire.waits(ticket);
                if done {
                    let failed = model.wire.failed(ticket);
                    let why = failed.map(|failure| match super::reason(&failure.why) {
                        Some(why) => format!("{unless}: {why}"),
                        None => (*unless).to_owned(),
                    });
                    let made = model.wire.born(ticket).map(|thread| thread.id.clone());
                    over.push((*pane, why, of.clone().zip(made)));
                }
                !done
            });
        }
    }
    for (pane, why, made) in &over {
        if let Some(why) = why {
            super::note(win, *pane, Some(why.clone()));
        }
        // The person may have picked another session meanwhile: that one stays.
        let hub = win.hub.try_borrow().ok();
        let here = |of: &ThreadId| {
            let now = hub.as_ref().and_then(|hub| shown(hub, *pane));
            now.is_some_and(|now| now.id == *of)
        };
        let fork = made.as_ref().filter(|(of, _)| here(of));
        drop(hub);
        if let Some((_, fork)) = fork {
            yd_ui::shown::show(win, fork.clone());
            narrow::opened(win);
            let said = "Forked. The first chat stays as it is";
            super::note(win, *pane, Some(said.to_owned()));
        }
    }
    !over.is_empty()
}

/// Whether the pane offers to go back in `thread`, and whether it asks about the files.
pub(crate) fn standing(hub: &Hub, pane: PaneId, thread: Option<&Thread>) -> Option<bool> {
    let (to, files) = hub.panes.get::<Back>(Some(pane))?.0.as_ref()?;
    let (of, _) = to.id().split_once('/')?;
    (of == thread?.id.as_str()).then_some(*files)
}

/// Goes back to the point offered.
fn taken(win: &mut Win, pane: PaneId, files: bool) {
    let to = win.hub.try_borrow().ok().and_then(|hub| {
        let (to, _) = hub.panes.get::<Back>(Some(pane))?.0.as_ref()?;
        Some(to.clone())
    });
    if let Some(to) = to {
        go(win, pane, to, files);
    }
}

/// A word that is pressed, as high as a line a finger can hit.
pub(crate) fn press(tokens: &Tokens, key: String, words: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label(words)
        .min_h(line_hit(tokens))
        .min_w(HIT.of(tokens))
        .center()
        .cursor(Cursor::Pointer)
        .child(text(words).font(META).color(colour(tokens.accent)))
}

/// The offer over the box: the terminal's two choices, and one more press before files move.
pub(super) fn line(tokens: &Tokens, key: &str, pane: PaneId, files: bool) -> El {
    let press = |part: &str, words: &'static str, act: fn(&mut Win, PaneId)| {
        press(tokens, format!("{key}.composer.back.{part}"), words)
            .on_press(move |win: &mut Win, _: &mut Tx| act(win, pane))
    };
    let words = match (files, touch(tokens)) {
        (true, true) => "Put back every file Yi changed since?",
        (false, true) => "Go back to before this answer?",
        (true, false) => "Every file Yi changed since goes back to how it was before this answer",
        (false, false) => {
            "Go back to before this answer. What was said since stays in the session tree"
        }
    };
    let choices = match files {
        true => vec![press("files.go", "Put the files back", |win, pane| {
            taken(win, pane, true)
        })],
        false => vec![
            press("talk", "Conversation", |win, pane| taken(win, pane, false)),
            press("files", "Conversation and files", |win, pane| {
                if let Ok(mut hub) = win.hub.try_borrow_mut()
                    && let Some(Back(Some((_, files)))) = hub.panes.get_mut::<Back>(Some(pane))
                {
                    *files = true;
                }
            }),
        ],
    };
    let out = press("cancel", "Cancel", |win, pane| {
        cancel(win, pane);
    });
    let choices = row().gap(14.0).center_y().children(choices).child(out);
    rune::col()
        .key(format!("{key}.composer.back"))
        .w_full()
        .gap(2.0)
        .child(text(words).font(META).color(colour(tokens.dim)).wrap())
        .child(choices)
}

/// The mockup's chat at rest, asked to go back to before its last answer.
pub(crate) fn scene(hub: &mut Hub) {
    crate::chat::pane::scenes::mockup(hub);
    let Hub { model, panes, .. } = hub;
    let Some(thread) = model.wire.threads.values_mut().next() else {
        return;
    };
    thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
    let to = message_address(&thread.id, &yd_core::ids::EntryId::new("prompt"));
    if let (Ok(to), Some(back)) = (to, panes.get_mut::<Back>(Some(SCENE_PANE))) {
        back.0 = Some((to, false));
    }
}
