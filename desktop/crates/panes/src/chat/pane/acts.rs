//! What a message offers under it in every layout, and the menu rows that do the same.

use std::time::Duration;

use rune::{Cursor, El, Icon, LiveRegion, Tx, row, text};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{
    ANSWER_COPY, ANSWER_REWIND, ANSWER_TRACE, MESSAGE_COPY, MESSAGE_EDIT, MESSAGE_FORK,
};
use yd_core::command::table::Target;
use yd_core::ids::{CommandId, PaneId, ThreadId, WindowId};
use yd_core::pane::PaneKind;
use yd_core::reduce::said::{Block, Said};
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::Message;
use yd_core::tokens::Tokens;
use yd_ui::grid_view::view::focused;
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::{HIT, PRESS, RADIUS_CHIP, touch};
use yd_ui::win::{Hub, Win};

use crate::chat::composer::{again, back};
use crate::chat::messages::{GAP, typed};
use crate::chat::pane::child::bound;
use crate::chat::pane::shown;
use crate::trace::pane as trace;
use yd_core::reduce::step::commands::message_address;

static COPY: Icon = line_icon!(
    "copy",
    r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4V4h11v1"/>"#
);
static DONE: Icon = line_icon!("copied", r#"<path d="m5 12.5 4.5 4.5L19 7.5"/>"#);

/// Points across a button's icon where there is a finger.
const ICON: f32 = 13.0;
/// How much of a finger's 44 points the row under a message is tall: 28.
const FOOT: f32 = 28.0 / 44.0;
static PEN: Icon = line_icon!("edit", r#"<path d="M4 20l1-4L16.5 4.5l3 3L8 19z"/>"#);
/// What the edit button is called where it says no more.
pub(crate) const EDIT: &str = "Edit and send again";

/// Seconds a copy says that it was made.
const SAID: f64 = 1.5;
/// The word a copy is answered with.
pub(crate) const COPIED: &str = "Copied";

/// The message last copied from, by its key or its address's id, and when its button says so no longer.
#[derive(Default)]
struct Copied(Option<(WindowId, String, f64)>);

/// The message whose button says it was just copied, by its key or its address's id.
pub(crate) fn copied(hub: &Hub) -> Option<&str> {
    let kept = hub.panes.get::<Copied>(None)?;
    kept.0.as_ref().map(|(_, key, _)| key.as_str())
}

/// Copies `words` for the message at `key`, whose button says so for a moment.
pub(crate) fn copy(win: &mut Win, tx: &mut Tx, key: String, words: String) {
    tx.copy(words);
    tx.announce(COPIED, LiveRegion::Polite);
    let until = tx.t() + SAID;
    tx.wake_after(Duration::from_secs_f64(SAID));
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(kept) = hub.panes.get_mut::<Copied>(None)
    {
        kept.0 = Some((win.window, key, until));
    }
}

/// Takes the word back once its moment is over; true when it went, so the window draws again.
pub fn tick(win: &mut Win, tx: &mut Tx) -> bool {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let Some(kept) = hub.panes.get_mut::<Copied>(None) else {
        return false;
    };
    let Some((_, _, until)) = kept.0.as_ref().filter(|(at, ..)| *at == win.window) else {
        return false;
    };
    let left = until - tx.t();
    if left > 0.0 {
        tx.wake_after(Duration::try_from_secs_f64(left).unwrap_or_default());
        return false;
    }
    kept.0 = None;
    true
}

/// The mockup's chat with its last prompt just copied.
pub(crate) fn scene(hub: &mut Hub) {
    super::scenes::mockup(hub);
    let mut threads = hub.model.wire.threads.values();
    let last = threads.find_map(|thread| {
        let mut messages = thread.transcript.messages.iter().enumerate().rev();
        messages.find(|(_, message)| message.opens_turn())
    });
    let key = format!("chat-0.message.{}", last.map_or(0, |(at, _)| at));
    if let Some(kept) = hub.panes.get_mut::<Copied>(None) {
        kept.0 = Some((WindowId(0), key, f64::MAX));
    }
}

/// The whole of a message as it was written: a person's words without what they attached, a
/// reply's Markdown; `answers` adds what its `answer` call carries.
pub(crate) fn words(said: &Said, answers: bool) -> String {
    let texts: Vec<&str> = said
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Text(words) => Some(words.as_str()),
            Block::Thinking(_) | Block::Call(_) => None,
        })
        .collect();
    if said.user {
        return typed(&texts.join("\n")).to_owned();
    }
    let answer = said.answer.as_ref().map(|answer| answer.words.as_str());
    let blank = texts.iter().all(|text| text.trim().is_empty());
    let texts = texts.into_iter().filter(|text| !text.trim().is_empty());
    let texts = texts.chain(answer.filter(|_| answers || blank));
    texts.collect::<Vec<_>>().join("\n\n")
}

/// The thread and the message `address`, `<thread>/<entry>`, names.
pub(crate) fn find<'a>(hub: &'a Hub, address: &Address) -> Option<(&'a Thread, &'a Message)> {
    let (thread, entry) = address.id().split_once('/')?;
    let mut threads = hub.model.wire.threads.values();
    let thread = threads.find(|kept| kept.id.as_str() == thread)?;
    let mut messages = thread.transcript.messages.iter();
    let named = |message: &&Message| {
        message
            .entry
            .as_ref()
            .is_some_and(|at| at.as_str() == entry)
    };
    Some((thread, messages.find(named)?))
}

/// The pane of `window` that shows the conversation of `thread`: the focused one, else the first.
pub(crate) fn chat(hub: &Hub, window: WindowId, thread: &ThreadId) -> PaneId {
    let grid = &hub.model.grid;
    let own = |pane: &PaneId| {
        grid.kind(*pane) == Some(PaneKind::Chat)
            && bound(hub, *pane).is_none()
            && shown(hub, *pane).is_some_and(|now| now.id == *thread)
    };
    let docked = grid
        .window(window)
        .into_iter()
        .flat_map(|window| window.layout.docked());
    let mut panes = focused(hub, window)
        .into_iter()
        .chain(docked.map(|(pane, _)| pane));
    panes.find(own).unwrap_or(SCENE_PANE)
}

/// The last message of `thread` the server has stored: where the whole session forks.
pub(crate) fn last(thread: &Thread) -> Option<Address> {
    let mut messages = thread.transcript.messages.iter().rev();
    let entry = messages.find_map(|message| message.entry.as_ref())?;
    message_address(&thread.id, entry).ok()
}

/// Carries out a message's own menu rows on the message `target` names; false for any other
/// command.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    let Target::Thing(address) = target else {
        return false;
    };
    if [MESSAGE_EDIT, ANSWER_TRACE, ANSWER_REWIND, MESSAGE_FORK].contains(&command) {
        let found = win.hub.try_borrow().ok().and_then(|hub| {
            let (thread, message) = find(&hub, address)?;
            let mut messages = thread.transcript.messages.iter();
            let at = messages.position(|other| std::ptr::eq(other, message))?;
            let to = message_address(&thread.id, message.entry.as_ref()?).ok()?;
            let pane = chat(&hub, win.window, &thread.id);
            Some((pane, at, to, message.opens_turn(), thread.id.clone()))
        });
        match found {
            Some((pane, at, ..)) if command == MESSAGE_EDIT => again::begin(win, tx, pane, at),
            Some((pane, at, ..)) if command == ANSWER_REWIND => back::offer(win, pane, at),
            Some((_, at, .., thread)) if command == ANSWER_TRACE => {
                trace::of_message(win, tx, thread, at);
            }
            Some((pane, _, to, prompt, _)) => back::fork(win, pane, to, !prompt),
            None => {}
        }
        return true;
    }
    if ![ANSWER_COPY, MESSAGE_COPY].contains(&command) {
        return false;
    }
    let words = win.hub.try_borrow().ok().and_then(|hub| {
        let (_, message) = find(&hub, address)?;
        Some(words(&message.said()?, false))
    });
    if let Some(words) = words {
        copy(win, tx, address.id().to_owned(), words);
    }
    true
}

/// One of a message's buttons: a finger's is its size and starts `up` points above its row; a
/// Mac's shows while the pointer is on the message, taking no more room than its line.
fn button(tokens: &Tokens, up: f32, key: String, label: &str, drawing: &'static Icon) -> El {
    let hit = HIT.of(tokens);
    let down = hit * (1.0 - FOOT) - up;
    let face = row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .center()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)));
    match touch(tokens) {
        // The row is lower than a finger: the button reaches past it both ways, its icon on it.
        true => face
            .size(hit, hit)
            .mt(-up)
            .mb(-down)
            .pb((down - up).max(0.0))
            .child(glyph(drawing, ICON, tokens.faint)),
        false => face
            .size(20.0, 13.0)
            .child(glyph(drawing, 11.0, tokens.dim)),
    }
}

/// The row under a message: its line, when it is shown, and its buttons, at the side the message
/// is on.
pub(crate) struct Foot<'a> {
    pub tokens: &'a Tokens,
    /// The message's key; what shows its buttons under the pointer is keyed by [`Foot::over`].
    pub key: &'a str,
    /// Whether it was just copied.
    pub copied: bool,
    pub user: bool,
    /// The empty space the message ends in, which a finger's buttons may reach into.
    pub pad: f32,
    /// For a prompt of the person's: its pane, its place in the transcript, and why it cannot be
    /// edited now.
    pub edit: Option<(PaneId, usize, Option<&'static str>)>,
}

impl Foot<'_> {
    /// What the message and its foot are lit by together.
    pub fn over(key: &str) -> String {
        format!("{key}.over")
    }

    pub fn view(&self, line: Option<El>, words: String) -> El {
        let tokens = self.tokens;
        let touch = touch(tokens);
        let hit = HIT.of(tokens);
        // The buttons cover neither the words above them nor the next message: what the space
        // between the two lacks is added over the row.
        let over = (hit * (1.0 - FOOT) - self.pad - GAP).max(0.0);
        let up = self.pad + over;
        let at = self.key.to_owned();
        let face = match self.copied {
            true => button(tokens, up, format!("{at}.copy"), COPIED, &DONE),
            false => button(tokens, up, format!("{at}.copy"), "Copy the message", &COPY),
        };
        let press = face.on_press(move |win: &mut Win, tx: &mut Tx| {
            copy(win, tx, at.clone(), words.clone());
        });
        let edit = self.edit.map(|(pane, at, refused)| {
            let face = button(
                tokens,
                up,
                format!("{}.edit", self.key),
                refused.unwrap_or(EDIT),
                &PEN,
            );
            let face = if refused.is_some() {
                face.opacity(0.4)
            } else {
                face
            };
            face.on_press(move |win: &mut Win, tx: &mut Tx| again::begin(win, tx, pane, at))
        });
        let said = self.copied.then(|| {
            let said = text(COPIED).font(META.lh(13.0)).color(colour(tokens.dim));
            said.key(format!("{}.copied", self.key))
        });
        let buttons = row().center_y().gap(2.0);
        // A finger's button is wider than its icon: it takes the pane's margin, so the icon stands
        // at the words' own edge.
        let inset = ((HIT.of(tokens) - ICON) / 2.0).min(super::MARGIN);
        let buttons = match (touch, self.user) {
            (true, true) => buttons.mr(-inset),
            (true, false) => buttons.ml(-inset),
            (false, _) => buttons,
        };
        // The buttons keep their places at the message's edge: the word comes on the inner side.
        let buttons = match self.user {
            true => buttons.children(said).children(edit).child(press),
            false => buttons.child(press).children(said),
        };
        // A copy is answered even once the pointer has left.
        let buttons = match touch || self.copied {
            true => buttons,
            false => buttons.group_opacity(0.0, 1.0),
        };
        let foot = row().w_full().gap(6.0).center_y();
        let foot = match self.user {
            true => foot.justify_end(),
            false => foot,
        };
        let foot = match touch {
            true => foot.h(hit * FOOT).mt(over - GAP),
            false => foot,
        };
        // On a Mac the line keeps its place at the edge; a finger's button is there instead.
        let foot = match self.user == touch {
            true => foot.children(line).child(buttons),
            false => foot.child(buttons).children(line),
        };
        foot.hover_group_shared(Self::over(self.key))
    }
}
