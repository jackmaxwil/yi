//! The composer: the draft, the model, effort and mode chips, send and stop, and what is
//! queued. One box in two sizes: the pane's, and the reading size of the document and New chat.

use std::collections::BTreeMap;
use std::path::Path;

use rune::{
    Cursor, El, FileDialogOptions, Icon, KeyEvent, PhotoPickerError, PhotoPickerOptions, PopupItem,
    PopupMenu, TextEdit, TextStyle, Tx, col, el, row, spacer, text, text_input,
};
use yd_core::address::attach::{AttachMsg, over};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::feed::{FILES, Table};
use yd_core::ids::{CommandId, PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{
    CANCEL, CHILD_ANSWER, NEW, NEW_IMPROVED, PROMPT, SEND_QUEUED, SET_OPTION, STEER, TAKE_BACK,
    UNQUEUE,
};
use yd_core::reduce::threads::{Run as State, Thread};
use yd_core::row::Rows;
use yd_core::tokens::Tokens;
use yd_core::wire::frame::Refusal;
use yd_ui::a11y;
use yd_ui::kit::button::hides_keyboard;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::pane::PaneCx;
use yd_ui::shown::DRAFT;
pub use yd_ui::shown::Draft;
use yd_ui::theme::look::{BODY, LABEL, META, READ_PROSE, colour};
use yd_ui::theme::scale::{HIT, PRESS, RADIUS_BUTTON, line_hit};
use yd_ui::win::{Hub, Win, dispatch, field};

use crate::chat::approval;
use crate::chat::messages::{line, short};
use crate::chat::pane::{View, shown, writes_to};
use crate::chat::question;

pub(crate) mod again;
pub(crate) mod back;
mod boxed;
pub mod editor;
pub(crate) mod history;
pub(crate) mod image;
pub(crate) mod limits;
mod list;
pub(crate) mod lists;
mod options;
mod paste;
pub(crate) mod rewrite;
pub(crate) mod secret;
mod slash;
mod suggest;
pub(crate) mod watching;

static PLUS: Icon = line_icon!("plus", r#"<path d="M12 5v14M5 12h14"/>"#);
static HIDE: Icon = line_icon!(
    "hide-keyboard",
    r#"<path d="M4 4h16a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM7 7.5h.01M12 7.5h.01M17 7.5h.01M8 11h8M9 18l3 3 3-3"/>"#
);
static SEND: Icon = line_icon!("send", r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#);

/// Chips in the reading-size box: 11.5 dim on 22.
const CHIP: TextStyle = TextStyle::new(11.5, 400.0).lh(16.0);
/// The options the model chip picks: its effort, then the model.
const MODEL: &[&str] = &["thought_level", "model"];

/// The turn, by its number, an Esc in the composer was pressed in while it ran: a second Esc
/// in the same turn stops it, and any other key forgets it.
#[derive(Clone, Copy, Default)]
pub struct Stopping(pub Option<usize>);

/// The draft text the pane last refused a list marker over: Esc, Backspace, Delete and the left
/// arrow mean no until the words change.
#[derive(Clone, Default)]
pub struct Marker(pub Option<String>);

/// Whether the pane's last Esc was pressed in `thread`'s running turn.
pub fn stopping(pane: &PaneCx<'_>, thread: &Thread) -> bool {
    let turn = thread.transcript.turns().len();
    pane.state::<Stopping>().and_then(|s| s.0) == Some(turn)
}

/// The draft the pane's composer last refused a marker over, for [`Composer::view`].
pub fn refused<'a>(pane: &PaneCx<'a>) -> Option<&'a str> {
    pane.state::<Marker>().and_then(|kept| kept.0.as_deref())
}

/// Where a sent draft goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Send {
    /// A prompt to the thread the pane shows.
    Prompt,
    /// The first prompt of a new thread in this folder.
    New(String),
    /// The answer to the question the child agent at this address waits on.
    Answer(Address),
}

/// How the box is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Form {
    /// In a pane: 10.5 type, the model and mode pickers, a 22 button.
    Pane,
    /// Reading size, led by Attach, with `gap` between words and chips.
    Reading { gap: f32 },
}

/// The words of the other sessions this pane has shown, and the session its draft is of: the
/// pane follows the session a window shows, and a draft belongs to one session.
#[derive(Default)]
struct Parked {
    thread: Option<ThreadId>,
    drafts: BTreeMap<ThreadId, TextEdit>,
}

/// The session the pane shows now, when its draft is another's.
fn elsewhere(hub: &Hub, pane: PaneId) -> Option<Option<ThreadId>> {
    let parked = hub.panes.get::<Parked>(Some(pane))?;
    let now = writes_to(hub, pane);
    (parked.thread.is_some() && parked.thread != now).then_some(now)
}

/// Parks the draft of the session the pane showed and takes up the shown one's; the first
/// session met claims the draft as it stands.
fn follow(win: &mut Win, pane: PaneId) {
    let Win { hub, edits, .. } = win;
    let Ok(mut hub) = hub.try_borrow_mut() else {
        return;
    };
    let now = writes_to(&hub, pane);
    let Some(next) = elsewhere(&hub, pane) else {
        if let Some(parked) = hub.panes.get_mut::<Parked>(Some(pane)) {
            parked.thread = parked.thread.take().or(now);
        }
        return;
    };
    let own = edits.entry(field(pane, DRAFT)).or_default();
    let Some(parked) = hub.panes.get_mut::<Parked>(Some(pane)) else {
        return;
    };
    let taken = next.as_ref().and_then(|next| parked.drafts.remove(next));
    let mut taken = taken.unwrap_or_default();
    taken.focused = own.focused;
    let left = std::mem::replace(own, taken.clone());
    if let Some(was) = parked.thread.take() {
        parked.drafts.insert(was, left);
    }
    parked.thread = next;
    if let Some(kept) = hub.panes.get_mut::<Draft>(Some(pane)) {
        kept.0 = taken;
    }
}

/// Whether a chat box of `thread` is in use: it holds words, keeps them for when it shows it
/// again, or writes an old message anew, which may have none.
pub fn holds(hub: &Hub, thread: &ThreadId) -> bool {
    let words = |edit: &TextEdit| !edit.text.trim().is_empty();
    // A closed pane's state stays in the hub, and nobody can clear the words in it.
    let open = |pane: Option<PaneId>| pane.filter(|pane| hub.model.grid.kind(*pane).is_some());
    let mut drawn = hub
        .panes
        .all::<Draft>()
        .filter(|(_, draft)| words(&draft.0));
    let mut parked = hub.panes.all::<Parked>();
    let of = hub.model.wire.threads.get(thread);
    let mut panes = hub.model.grid.panes.iter();
    panes.any(|pane| again::standing(hub, pane.id, of).is_some())
        || drawn.any(|(pane, _)| {
            let Some(pane) = open(pane) else { return false };
            let owner = hub.panes.get::<Parked>(Some(pane));
            let owner = owner.and_then(|parked| parked.thread.as_ref());
            owner.or_else(|| Some(&shown(hub, pane)?.id)) == Some(thread)
        })
        || parked.any(|(pane, parked)| {
            open(pane).is_some() && parked.drafts.get(thread).is_some_and(words)
        })
}

/// Whether the window's field is the one to trust: it holds the keyboard, or it still says
/// what the hub last heard. Otherwise another window changed the draft since.
fn current_edit(own: &TextEdit, kept: Option<&Draft>) -> bool {
    own.focused || kept.is_none_or(|kept| kept.0.text == own.text)
}

/// The field Rune edits: this window's own, seeded from the hub's draft.
pub(crate) fn edit(win: &mut Win, pane: PaneId) -> &mut TextEdit {
    follow(win, pane);
    let Win { hub, edits, .. } = win;
    let hub = hub.try_borrow().ok();
    let kept = hub
        .as_ref()
        .and_then(|hub| hub.panes.get::<Draft>(Some(pane)));
    let own = edits.entry(field(pane, DRAFT)).or_default();
    if !current_edit(own, kept) {
        *own = kept.map(|kept| kept.0.clone()).unwrap_or_default();
    }
    own
}

/// The field to draw. Invariant: Rune keeps focus and caret in the edit the view draws, so
/// this is the one `on_edit` returns whenever the window has it.
pub fn drawn<'a>(pane: &PaneCx<'a>) -> Option<&'a TextEdit> {
    if let Some(now) = elsewhere(pane.hub, pane.pane) {
        let parked = pane.state::<Parked>();
        return parked.and_then(|parked| parked.drafts.get(now.as_ref()?));
    }
    let kept = pane.state::<Draft>();
    let own = pane
        .edits
        .and_then(|edits| edits.get(&field(pane.pane, DRAFT)));
    own.filter(|own| current_edit(own, kept))
        .or(kept.map(|kept| &kept.0))
}

/// Copies the window's field to the hub after each change, so it travels with the pane.
fn sync(win: &mut Win, pane: PaneId) {
    let draft = Draft(edit(win, pane).clone());
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    // Typing is no message of the model's: the composer says the person is here.
    hub.model.acted = true;
    if let Some(kept) = hub.panes.get_mut::<Unattached>(Some(pane)) {
        kept.0 = None;
    }
    if let Some(kept) = hub.panes.get_mut::<Draft>(Some(pane)) {
        *kept = draft;
    }
}

/// The run `command` makes of the pane's thread, or of a new thread in the folder.
fn aimed(
    win: &Win,
    pane: PaneId,
    to: &Send,
    command: CommandId,
    words: Option<String>,
) -> Option<Run> {
    let target = match to {
        Send::Prompt => shown(&*win.hub.try_borrow().ok()?, pane)?.address().ok()?,
        Send::New(folder) => Address::new(Kind::Place, folder.as_str()).ok()?,
        Send::Answer(child) => child.clone(),
    };
    Some(Run {
        command,
        target: Target::Thing(target),
        text: words,
    })
}

fn thread_run(win: &Win, pane: PaneId, command: CommandId, words: Option<String>) -> Option<Run> {
    aimed(win, pane, &Send::Prompt, command, words)
}

fn clear(win: &mut Win, pane: PaneId) {
    history::forget(win, pane);
    paste::forget(win, pane);
    // Incident: a field that gave up the keyboard to the Send press was filled again from the
    // kept draft, so the sent words stayed in the box; both copies are emptied.
    put(win, pane, String::new());
    sync(win, pane);
}

/// Return and the Send button: the draft is sent, once Yi rewrote it where it does.
fn submit(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, to: &Send) {
    if *to == Send::Prompt && again::submitted(win, pane) {
        return;
    }
    if *to != Send::Prompt || !rewrite::submitted(win, pane) {
        send(win, tx, pane, key, to);
    }
}

/// Sends the draft: a prompt, which the server queues while a turn runs, or a new thread.
/// With nothing written it sends the prompts a Stop held; a slash line is a command.
fn send(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, to: &Send) {
    let draft = edit(win, pane).text.clone();
    let words = list::strip_end(&draft).trim().to_owned();
    if words.is_empty() {
        if *to == Send::Prompt {
            send_queued(win, pane);
        }
        return;
    }
    let words = match (to, slash::read(&words)) {
        (Send::Prompt, slash::Typed::Command(line)) => {
            let line = line.to_owned();
            clear(win, pane);
            return slash::run(win, tx, pane, key, &line);
        }
        (Send::Prompt, slash::Typed::Words(said)) => said.to_owned(),
        (Send::New(_) | Send::Answer(_), _) => words,
    };
    if *to == Send::Prompt && question::typed(win, pane, &paste::expand(win, pane, &words)) {
        return clear(win, pane);
    }
    let attached = win.hub.try_borrow().ok();
    let attached = attached.is_some_and(|hub| !hub.model.attached.things.is_empty());
    let command = match to {
        Send::Prompt => says(win, pane),
        Send::New(_) if rewrite::eligible(&words, attached) => NEW_IMPROVED,
        Send::New(_) => NEW,
        Send::Answer(_) => CHILD_ANSWER,
    };
    if matches!(to, Send::New(folder) if yd_ui::shown::stuck(win, folder)) {
        return;
    }
    let words = paste::expand(win, pane, &words);
    if !fits(win, pane, &words) {
        return;
    }
    let Some(run) = aimed(win, pane, to, command, Some(words)) else {
        return;
    };
    clear(win, pane);
    if let Send::New(folder) = to {
        crate::new_chat::view::record(win, folder);
        yd_ui::shown::sent(win, pane, run.text.clone().unwrap_or_default());
        // Sent from a phone's session list, the chat it makes is what shows next.
        yd_ui::grid_view::view::narrow::opened(win);
    }
    dispatch(win, Msg::Command(Route::Wire, run));
    // What was attached went with these words; it does not go with the next ones too.
    dispatch(win, Msg::Attach(AttachMsg::Clear));
}

/// Opens the system's file chooser; the file chosen is attached to the next prompt.
fn attach(_: &mut Win, tx: &mut Tx) {
    choose(tx, "Attach a File", Vec::new());
}

/// Image types the chooser offers where the system has no photo library to pick from.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "heic"];

/// Opens the photo library, or on a system with none the chooser over image files; the image
/// picked is attached to the next prompt, or the box says why it was not.
fn attach_image(tx: &mut Tx, pane: PaneId) {
    let images = || {
        vec![(
            "Images".to_owned(),
            IMAGES.iter().map(|e| (*e).to_owned()).collect(),
        )]
    };
    tx.pick_photos(
        PhotoPickerOptions::new(),
        move |win: &mut Win, picked, tx: &mut Tx| match picked {
            Ok(handles) => {
                let handles = handles.unwrap_or_default();
                let said = handles.iter().find_map(|h| image::picked(win, h));
                note(win, pane, said);
            }
            Err(PhotoPickerError::Unsupported) => choose(tx, "Attach an Image", images()),
            Err(PhotoPickerError::Failed(why)) => {
                note(
                    win,
                    pane,
                    Some(format!("The photo library failed: {}", line(&why, 120))),
                );
                choose(tx, "Attach an Image", images());
            }
        },
    );
}

/// What became of the last image picked, if not sent whole: over the box until the draft changes.
#[derive(Default)]
pub struct Unattached(pub Option<String>);

/// `row` as a line of what waits: a press on it leaves the keyboard as it is, else the lines move
/// under the finger. Words alone take no press, so the row takes theirs.
fn waiting(row: El) -> El {
    row.preserve_focus_on_press(true).on_press(|_: &mut Win| {})
}

/// Why the server refused, or could not be asked, in words a person can use: none when all it
/// gave is an entry's id, as a Yi before this one does of a branch that was left.
fn reason(why: &Refusal) -> Option<String> {
    let id = |c: char| c.is_ascii_hexdigit() || c == '-';
    match why {
        Refusal::Server { code: -32601, .. } => Some("this host's Yi is too old for it".to_owned()),
        Refusal::Server { message, .. } => {
            let named = message.split(|c| !id(c)).any(|word| word.len() == 36);
            (!named).then(|| message.clone())
        }
        other => Some(other.to_string()),
    }
}

fn note(win: &mut Win, pane: PaneId, why: Option<String>) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(kept) = hub.panes.get_mut::<Unattached>(Some(pane))
    {
        kept.0 = why;
    }
}

/// Whether `words` and what is attached go in one message; else the box keeps both and says why.
fn fits(win: &mut Win, pane: PaneId, words: &str) -> bool {
    let hub = win.hub.try_borrow().ok();
    let why = hub.and_then(|hub| over(words, &hub.model.attached.things));
    let fits = why.is_none();
    if !fits {
        note(win, pane, why);
    }
    fits
}

fn choose(tx: &mut Tx, title: &str, filters: Vec<(String, Vec<String>)>) {
    let options = FileDialogOptions {
        title: title.to_owned(),
        filters,
        ..FileDialogOptions::default()
    };
    tx.open_file(options, |win: &mut Win, chosen, _tx: &mut Tx| {
        let chosen = chosen.ok().flatten();
        let Some(path) = chosen.as_deref().and_then(Path::to_str) else {
            return;
        };
        let Ok(address) = Address::new(Kind::File, path) else {
            return;
        };
        let label = path.rsplit('/').next().unwrap_or(path).to_owned();
        let thing = Thing {
            label,
            address,
            excerpt: None,
            image: None,
        };
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    });
}

/// Puts `words` in the pane's composer with the caret after them, and the keyboard there.
pub(crate) fn begin(win: &mut Win, tx: &mut Tx, pane: PaneId, words: &str) {
    put(win, pane, words.to_owned());
    let key = format!(
        "{}-{}.composer.input",
        yd_core::pane::PaneKind::Chat.slug(),
        pane.0
    );
    tx.focus_when_shown(key, false);
}

/// Puts `words` after what the box of `pane` already holds, and the keyboard there; `key` is the
/// composer's own. Invariant: what the person wrote is never lost to a question a row begins.
pub(crate) fn add(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, words: &str) {
    follow(win, pane);
    let kept = edit(win, pane).text.trim_end().to_owned();
    let text = match (kept.is_empty(), words.is_empty()) {
        (true, _) => words.to_owned(),
        (false, true) => kept,
        (false, false) => format!("{kept}\n{words}"),
    };
    put(win, pane, text);
    tx.focus_when_shown(format!("{key}.composer.input"), false);
}

/// Sends `words` to the pane's thread as the person's own reply, as Send does with a draft.
pub(crate) fn reply(win: &mut Win, pane: PaneId, words: &str) {
    if fits(win, pane, words)
        && let Some(run) = thread_run(win, pane, says(win, pane), Some(words.to_owned()))
    {
        dispatch(win, Msg::Command(Route::Wire, run));
        dispatch(win, Msg::Attach(AttachMsg::Clear));
    }
}

/// How the pane's thread is sent words, as the terminal's Return does: into the turn it runs, else
/// as a prompt. Words with something attached wait for the turn's end, since a turn takes words.
fn says(win: &Win, pane: PaneId) -> CommandId {
    let joins = win.hub.try_borrow().is_ok_and(|hub| {
        let bare = hub.model.attached.things.is_empty();
        bare && shown(&hub, pane).is_some_and(|thread| hub.model.wire.joins(&thread.id))
    });
    if joins { STEER } else { PROMPT }
}

/// Takes the queued prompt `words` back, into the empty box when it is to be edited.
fn take_back(win: &mut Win, pane: PaneId, words: &str, edited: bool) {
    if edited && !edit(win, pane).text.trim().is_empty() {
        let why = "Send or clear what is in the box first";
        return note(win, pane, Some(why.to_owned()));
    }
    let things = win.hub.try_borrow().ok().and_then(|hub| {
        let waiting = hub.model.wire.recallable(&shown(&hub, pane)?.id);
        let (_, things) = waiting.into_iter().rev().find(|(said, _)| *said == words)?;
        let off = |thing: &&Thing| hub.model.attached.number(&thing.address).is_none();
        Some(things.iter().filter(off).cloned().collect::<Vec<_>>())
    });
    let command = if edited { TAKE_BACK } else { UNQUEUE };
    let Some(run) = thread_run(win, pane, command, Some(words.to_owned())) else {
        return;
    };
    note(win, pane, None);
    for thing in things.into_iter().flatten().filter(|_| edited) {
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    }
    back::send(win, pane, run, "Not done", None);
}

/// Up in the empty box: the newest queued prompt comes back to be edited; false when none waits.
fn recalled(win: &mut Win, pane: PaneId) -> bool {
    let newest = win.hub.try_borrow().ok().and_then(|hub| {
        let waiting = hub.model.wire.recallable(&shown(&hub, pane)?.id);
        waiting.last().map(|(words, _)| (*words).to_owned())
    });
    let Some(words) = newest else {
        return false;
    };
    take_back(win, pane, &words, true);
    true
}

fn send_queued(win: &mut Win, pane: PaneId) {
    if let Some(run) = thread_run(win, pane, SEND_QUEUED, None) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

fn stop(win: &mut Win, pane: PaneId) {
    if let Some(run) = thread_run(win, pane, CANCEL, None) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

/// With nothing written, the keys go to the approval card; Return attaches the first file an
/// `@` word finds, or runs the first verb a `/` word lists. Esc in New chat leaves the page.
fn keys(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, event: &KeyEvent, to: &Send) -> bool {
    // Escape is for what lies over the panes first, and a field's never reaches the window.
    if event.key == rune::Key::Escape && yd_ui::menu::command_box::uncover(win) {
        return true;
    }
    let page = matches!(to, Send::New(_));
    if page && event.key == rune::Key::Escape {
        return yd_ui::shown::leave(win);
    }
    if event.key != rune::Key::Escape {
        arm(win, pane, None);
    }
    if *to == Send::Prompt && suggest::key(win, tx, pane, key, event) {
        return true;
    }
    if *to == Send::Prompt && history::key(win, tx, pane, event) {
        return true;
    }
    if options::key(win, tx, pane, key, event, to) {
        return true;
    }
    if list::takes(event) && list::take(win, pane) {
        return true;
    }
    if list::refuses(event) {
        list::refuse(win, pane);
    }
    if !page && editor::key(win, tx, pane, key, event) {
        return true;
    }
    if event.key == rune::Key::Enter {
        let draft = edit(win, pane).text.clone();
        let verb = slash::matching(&draft).and_then(|found| found.first().map(|(name, _)| *name));
        if let (Send::Prompt, Some(verb), false) = (to, verb, event.mods.shift) {
            clear(win, pane);
            slash::run(win, tx, pane, key, verb);
            return true;
        }
        if !event.mods.shift && lists::enter(win, pane, to) {
            return true;
        }
        let hub = win.hub.try_borrow().ok();
        let files = hub.as_ref().and_then(|hub| hub.model.tables.get(FILES));
        let first = files.and_then(|files| found(files, &draft).into_iter().next());
        drop(hub);
        if let Some(path) = first {
            pick(win, pane, &path);
            return true;
        }
        if !event.mods.shift && list::take(win, pane) {
            return true;
        }
    }
    if *to == Send::Prompt && rewrite::key(win, pane, event) {
        return true;
    }
    if event.key == rune::Key::Escape && list::refuse(win, pane) {
        return true;
    }
    if event.key == rune::Key::Escape && *to == Send::Prompt && lists::close(win, pane) {
        return true;
    }
    let left = |win: &mut Win| back::cancel(win, pane) || again::cancel(win, pane);
    if event.key == rune::Key::Escape && *to == Send::Prompt && left(win) {
        return true;
    }
    let empty = edit(win, pane).text.is_empty();
    if !page && crate::chat::pane::moves::key(win, tx, pane, event, empty) {
        return true;
    }
    // New chat shows no ask's card, so its keys answer none.
    if !page && empty && approval::key(win, tx, pane, event) {
        return true;
    }
    let empty = |win: &mut Win| edit(win, pane).text.is_empty();
    let twice =
        |win: &mut Win, tx: &mut Tx| empty(win) && super::pane::tree::twice(win, tx, pane, key);
    event.key == rune::Key::Escape && *to == Send::Prompt && (escape(win, pane) || twice(win, tx))
}

fn arm(win: &mut Win, pane: PaneId, turn: Option<usize>) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if let Some(kept) = hub.panes.get_mut::<Stopping>(Some(pane)) {
        kept.0 = turn;
    }
}

/// Esc while the shown thread's turn runs: the first says a second stops it, the second does.
fn escape(win: &mut Win, pane: PaneId) -> bool {
    let (turn, armed) = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        let running = |t: &&Thread| {
            matches!(t.state, State::Running | State::NeedsYou) || hub.model.wire.advising(&t.id)
        };
        let Some(thread) = shown(&hub, pane).filter(running) else {
            return false;
        };
        let turn = thread.transcript.turns().len();
        let armed = hub.panes.get::<Stopping>(Some(pane)).and_then(|s| s.0);
        (turn, armed == Some(turn))
    };
    if armed {
        arm(win, pane, None);
        stop(win, pane);
    } else {
        arm(win, pane, Some(turn));
    }
    true
}

/// Files of the shown thread's project a finder lists at most.
const MAX_FOUND: usize = 6;

/// The word being written after an `@`, when the draft ends in one.
fn asking(draft: &str) -> Option<&str> {
    let last = draft.rsplit(char::is_whitespace).next()?;
    last.strip_prefix('@')
}

/// The project's files whose path holds the `@` word, shortest first.
fn found(files: &Table, draft: &str) -> Vec<String> {
    let Some(word) = asking(draft).map(str::to_lowercase) else {
        return Vec::new();
    };
    let rows = (0..files.len()).filter_map(|n| files.get(n));
    let rows = rows.filter(|row| row.words("kind") == Some("file"));
    let mut paths: Vec<&str> = rows
        .map(|row| row.id.as_str())
        .filter(|path| path.to_lowercase().contains(&word))
        .collect();
    paths.sort_by_key(|path| (path.len(), *path));
    paths
        .into_iter()
        .take(MAX_FOUND)
        .map(str::to_owned)
        .collect()
}

/// Attaches the file `path` and takes its `@` word out of the draft.
fn pick(win: &mut Win, pane: PaneId, path: &str) {
    let Ok(address) = Address::new(Kind::File, path) else {
        return;
    };
    let text = edit(win, pane).text.clone();
    let kept = text
        .rsplit_once('@')
        .map_or("", |(kept, _)| kept)
        .to_owned();
    put(win, pane, kept);
    let thing = Thing {
        label: path.to_owned(),
        address,
        excerpt: None,
        image: None,
    };
    dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
}

/// The box gives up the keyboard for a field that comes over it.
pub(crate) fn let_go(win: &mut Win, pane: PaneId) {
    // Incident: a slash line's Return clears the draft, and a field changed in the same step
    // with its model still focused keeps the keyboard over any focus asked for.
    if let Some(draft) = win.edits.get_mut(&field(pane, DRAFT)) {
        draft.focused = false;
    }
}

/// Sets the draft to `text`, the caret at its end.
pub(crate) fn put(win: &mut Win, pane: PaneId, text: String) {
    follow(win, pane);
    // The hub's copy first: a field that lost the keyboard is seeded again from it.
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(draft) = hub.panes.get_mut::<Draft>(Some(pane))
    {
        draft.0.replace_text(text.clone());
    }
    let draft = edit(win, pane);
    let end = text.len();
    draft.replace_text(text);
    draft.set_caret(end);
}

/// The current choice's name of the option `id`.
pub(crate) fn current(thread: &Thread, id: &str) -> Option<String> {
    picked(thread, id, None)
}

/// The value of option `id`: the thread's own, or for a new thread the one `starting` holds.
fn value<'a>(
    thread: &'a Thread,
    id: &str,
    starting: Option<&'a [(String, String)]>,
) -> Option<&'a str> {
    match starting {
        Some(starting) => {
            (starting.iter().find(|(option, _)| option == id)).map(|(_, value)| value.as_str())
        }
        None => (thread.option(id)).map(|option| option.current_value.as_str()),
    }
}

/// The name of the choice of option `id` that [`value`] gives.
fn picked(thread: &Thread, id: &str, starting: Option<&[(String, String)]>) -> Option<String> {
    let option = thread.option(id)?;
    let value = value(thread, id, starting)?;
    let choice = option.options.iter().find(|c| c.value == value);
    Some(line(choice.map_or(value, |c| &c.name), 40))
}

/// The picker's groups, each item `<option>=<value>`, its name and whether it is current:
/// the options of `ids` in turn, and of the models those any thread answered with first.
pub(crate) fn groups(
    hub: &Hub,
    thread: &Thread,
    ids: &[&str],
    starting: Option<&[(String, String)]>,
) -> Vec<Vec<(String, String, bool)>> {
    let said = hub
        .model
        .wire
        .threads
        .values()
        .flat_map(|t| t.transcript.messages.iter());
    let used: Vec<String> = said.filter_map(said_model).collect();
    let mut out = Vec::new();
    for id in ids {
        let Some(option) = thread.option(id) else {
            continue;
        };
        let models = *id == "model";
        let now = value(thread, id, starting);
        let (first, rest): (Vec<_>, Vec<_>) =
            (option.options.iter()).partition(|c| models && used.contains(&c.value));
        for group in [first, rest].into_iter().filter(|g| !g.is_empty()) {
            let items = group.into_iter().map(|c| {
                let picked = now == Some(c.value.as_str());
                (format!("{id}={}", c.value), line(&c.name, 60), picked)
            });
            out.push(items.collect());
        }
    }
    out
}

/// The `provider/model` an answer came from.
fn said_model(message: &yd_core::reduce::turns::Message) -> Option<String> {
    message
        .said()
        .filter(|said| !said.user)
        .map(|said| said.model)
}

/// A picker over the choices of `ids`, one group each; a pick sets that option. In New chat
/// (`fresh`) it lists the window's thread's choices and a pick waits for the thread to be made.
fn picker(
    win: &mut Win,
    tx: &mut Tx,
    pane: PaneId,
    ids: &'static [&'static str],
    anchor: String,
    fresh: bool,
) {
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let (thread, starting) = match fresh {
        true => (
            yd_ui::shown::thread(&hub, win.window),
            Some(hub.model.wire.fresh()),
        ),
        false => (shown(&hub, pane), None),
    };
    let Some(thread) = thread else {
        return;
    };
    let mut menu = PopupMenu::new();
    let groups = groups(&hub, thread, ids, starting.as_deref());
    for (n, group) in groups.into_iter().enumerate() {
        if n > 0 {
            menu = menu.separator();
        }
        let items = group
            .into_iter()
            .map(|(id, name, picked)| PopupItem::new(id, name).checked(picked));
        menu = menu.items(items);
    }
    drop(hub);
    tx.popup_menu(
        menu,
        anchor.as_str(),
        move |win: &mut Win, picked, _tx: &mut Tx| {
            if let Some(picked) = picked {
                set_option(win, pane, fresh, picked);
            }
        },
    );
}

/// Sets `<option>=<value>` on the pane's thread, or on the thread New chat (`fresh`) makes.
fn set_option(win: &mut Win, pane: PaneId, fresh: bool, picked: &str) {
    let text = Some(picked.to_owned());
    let run = match fresh {
        true => Some(Run {
            text,
            ..Run::new(SET_OPTION)
        }),
        false => thread_run(win, pane, SET_OPTION, text),
    };
    if let Some(run) = run {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

const ATTACH_IMAGE: &str = "attach.image";
/// The plus menu's row that opens the model picker, on a phone.
const MODEL_PICKER: &str = "picker.model";
const ATTACH_FILE: &str = "attach.file";

/// The settings the plus menu holds, by id and as named: each one row on a phone, its choices a
/// list of their own.
const SETTINGS: [(&str, &str); 3] = [
    ("mode", "Permissions"),
    ("improve", "Improve"),
    ("view", "View"),
];

/// The choices of the plus menu's setting `which`, the one in force checked.
fn choices(hub: &Hub, window: WindowId, pane: PaneId, fresh: bool, which: &str) -> Vec<PopupItem> {
    let thread = match fresh {
        true => yd_ui::shown::thread(hub, window),
        false => shown(hub, pane),
    };
    let starting = fresh.then(|| hub.model.wire.fresh());
    match which {
        "mode" => {
            let modes = thread.map(|thread| groups(hub, thread, &["mode"], starting.as_deref()));
            let modes = modes.unwrap_or_default().into_iter().flatten();
            modes
                .map(|(id, name, on)| PopupItem::new(id, name).checked(on))
                .collect()
        }
        "improve" if HIT.of(&hub.model.tokens) > 0.0 => {
            rewrite::items(rewrite::position(&hub.model.wire, thread, fresh))
        }
        "view" if !fresh => {
            let now = View::of(hub);
            let choices = View::ALL.iter();
            choices
                .map(|view| {
                    let id = format!("view={}", view.slug());
                    PopupItem::new(id, view.name()).checked(*view == now)
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The plus button's menu: attachments and the [`SETTINGS`], under a heading each (a row nothing
/// picks); on a phone or a narrow window each is one row, its choices opened in the menu's place.
fn actions(hub: &Hub, window: WindowId, pane: PaneId, fresh: bool) -> PopupMenu {
    let heading = |id: &str, words: &str| PopupItem::new(id, words).enabled(false);
    let touch = HIT.of(&hub.model.tokens) > 0.0;
    let rows = touch || yd_ui::grid_view::view::narrow::of(hub, window).is_some();
    let mut menu = PopupMenu::new()
        .item(PopupItem::new(ATTACH_IMAGE, "Attach Image").symbol("photo"))
        .item(PopupItem::new(ATTACH_FILE, "Attach File").symbol("paperclip"))
        .separator();
    for (which, name) in SETTINGS {
        let items = choices(hub, window, pane, fresh, which);
        if items.is_empty() {
            continue;
        }
        if rows {
            let now = items
                .iter()
                .find(|item| item.is_checked())
                .map(PopupItem::title);
            let said = now.map_or_else(|| format!("{name} ›"), |now| format!("{name} · {now} ›"));
            menu = menu.item(PopupItem::new(format!("go.{which}"), said));
        } else {
            let id = format!("heading.{which}");
            menu = menu.separator().item(heading(&id, name)).items(items);
        }
        // A phone's composer row is the plus, the box and Send: the model is here.
        if which == "mode" && touch {
            let thread = match fresh {
                true => yd_ui::shown::thread(hub, window),
                false => shown(hub, pane),
            };
            let starting = fresh.then(|| hub.model.wire.fresh());
            let model = thread.and_then(|t| picked(t, "model", starting.as_deref()));
            let effort = thread.and_then(|t| picked(t, "thought_level", starting.as_deref()));
            let named = match (model, effort) {
                (Some(model), Some(effort)) => format!("Model · {} · {effort} ›", short(&model)),
                (Some(model), None) => format!("Model · {} ›", short(&model)),
                (None, _) => "Model ›".to_owned(),
            };
            menu = menu.item(PopupItem::new(MODEL_PICKER, named).symbol("cpu"));
        }
    }
    menu
}

/// Opens the plus button's menu at `anchor` and carries out what is picked.
fn act(win: &mut Win, tx: &mut Tx, pane: PaneId, anchor: &str, fresh: bool) {
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let menu = actions(&hub, win.window, pane, fresh);
    drop(hub);
    let open = anchor.to_owned();
    tx.popup_menu(menu, anchor, move |win: &mut Win, picked, tx: &mut Tx| {
        if picked == Some(MODEL_PICKER) {
            return picker(win, tx, pane, MODEL, open.clone(), fresh);
        }
        if let Some(which) = picked.and_then(|picked| picked.strip_prefix("go.")) {
            return setting(win, tx, pane, &open, fresh, which);
        }
        apply(win, tx, pane, fresh, picked);
    });
}

/// The choices of the plus menu's setting `which` in the menu's place, under a row back to it.
fn setting(win: &mut Win, tx: &mut Tx, pane: PaneId, anchor: &str, fresh: bool, which: &str) {
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let name = SETTINGS
        .iter()
        .find(|(id, _)| *id == which)
        .map_or(which, |(_, name)| name);
    let items = choices(&hub, win.window, pane, fresh, which);
    drop(hub);
    let menu = PopupMenu::new()
        .item(PopupItem::new("back", format!("‹ {name}")))
        .separator();
    let open = anchor.to_owned();
    tx.popup_menu(
        menu.items(items),
        anchor,
        move |win: &mut Win, picked, tx: &mut Tx| match picked {
            Some("back") => act(win, tx, pane, &open, fresh),
            picked => apply(win, tx, pane, fresh, picked),
        },
    );
}

/// Carries out the plus menu's pick `picked`: an attachment, a view, a rewrite or an option.
fn apply(win: &mut Win, tx: &mut Tx, pane: PaneId, fresh: bool, picked: Option<&str>) {
    if picked.is_some_and(|id| rewrite::picked(win, pane, fresh, id)) {
        return;
    }
    let view = picked
        .and_then(|picked| picked.strip_prefix("view="))
        .and_then(View::from_slug);
    match (picked, view) {
        (_, Some(view)) => view.choose(win),
        (Some(ATTACH_IMAGE), None) => attach_image(tx, pane),
        (Some(ATTACH_FILE), None) => attach(win, tx),
        (Some(picked), None) => set_option(win, pane, fresh, picked),
        (None, None) => {}
    }
}

/// An effort as the model chip marks it: the two long names cut to three letters.
fn mark(effort: &str) -> &str {
    match effort {
        "minimal" => "min",
        "medium" => "med",
        other => other,
    }
}

/// What the composer draws from.
pub struct Composer<'a> {
    pub key: &'a str,
    pub pane: PaneId,
    pub tokens: &'a Tokens,
    /// The thread whose mode and model the chips show, and whose turn send stops.
    pub thread: Option<&'a Thread>,
    /// A typed `/advise` of that thread is out, which send stops too.
    pub advising: bool,
    /// What the thread New chat makes starts on, shown in place of [`Composer::thread`]'s.
    pub starting: &'a [(String, String)],
    /// The field to draw: [`drawn`].
    pub draft: Option<&'a TextEdit>,
    pub queued: Vec<&'a str>,
    /// How many of them, the first ones, Yi has, and whether the running turn is to read them.
    pub joining: (usize, bool),
    /// Those of them that can still be taken back.
    pub recall: Vec<&'a str>,
    /// The queue waits for a Send, since the turn it waited on was stopped.
    pub held: bool,
    /// The draft text a marker was refused over: [`refused`].
    pub refused: Option<&'a str>,
    /// The shown thread's project files, which an `@` word finds.
    pub files: Option<&'a Table>,
    /// What the empty box says, and its spoken name; a blank box is named "Message".
    pub hint: &'static str,
    /// One Esc was pressed in the running turn: [`stopping`].
    pub stopping: bool,
    /// The pane's rewrite control, where its box rewrites.
    pub rewrite: Option<&'a rewrite::Control>,
    /// What its improve control stands at: [`rewrite::position`]; none draws no control.
    pub improve: Option<Option<yd_core::reduce::threads::RewriteLength>>,
    /// The reverse-i-search line while one is open: [`history::line`].
    pub search: Option<String>,
    /// What became of the last image picked: [`Unattached`].
    pub unattached: Option<&'a str>,
    /// A sent message is written again here, and whether it is on its way: [`again::standing`].
    pub again: Option<(bool, Vec<String>)>,
    /// Going back to an earlier point is offered, and whether it asks about the files:
    /// [`back::standing`].
    pub back: Option<bool>,
    /// The skills a `$` lists: [`lists::known`].
    pub skills: Option<&'a yd_core::reduce::state::Skills>,
    /// The usage limits a `/quota` shows: [`limits::standing`].
    pub limits: Option<&'a yd_core::reduce::state::Limits>,
    /// The watchers a `/watch` shows, and the time they are read against: [`watching::standing`].
    pub watching: Option<(&'a yd_core::reduce::state::Watching, yd_core::ids::Millis)>,
    /// The value a `/secret` asks for: [`secret::standing`].
    pub secret: Option<secret::Card<'a>>,
    pub form: Form,
    /// The window's height above the keyboard, in the view's points: a phone's box grows to two
    /// fifths of it before it scrolls. 0 keeps a pane's six lines.
    pub room: f32,
    pub send: Send,
}

impl Composer<'_> {
    pub fn view(&self) -> El {
        let whole = col().key(format!("{}.composer.whole", self.key));
        let whole = whole.w_full().shrink().min_h(0.0).gap(4.0);
        let list = self.list().map(|list| lists::alone(self.tokens, list));
        whole.children(list).child(self.under())
    }

    /// The open card, for [`lists::above`].
    pub fn over(&self) -> Vec<El> {
        let (tokens, key, pane) = (self.tokens, self.key, self.pane);
        let limits = self.limits.map(|of| limits::card(tokens, key, pane, of));
        let watching = self.watching;
        let watching = watching.map(|(of, now)| watching::card(tokens, key, pane, of, now));
        let secret = self.secret.as_ref();
        let secret = secret.map(|of| secret::card(tokens, key, pane, of));
        let cards = [limits, watching, secret].into_iter().flatten();
        cards.collect()
    }

    /// The list the draft's last word opens.
    pub(crate) fn list(&self) -> Option<El> {
        let draft = self.draft.map_or("", |draft| draft.text.as_str());
        let picks = || lists::menu(self.tokens, self.key, self.pane, draft, self.skills);
        (self.finder(draft).or_else(|| self.commands(draft))).or_else(picks)
    }

    /// The box, and the lines that belong to it.
    pub fn under(&self) -> El {
        let tokens = self.tokens;
        let pane = self.pane;
        let blank = TextEdit::new("");
        let draft = self.draft.unwrap_or(&blank);
        let (style, lines) = match self.form {
            Form::Pane if self.room > 0.0 => {
                let style = BODY.lh(21.0);
                let most = self.room * 0.4 / style.line_height;
                (style, (most as usize).max(6))
            }
            Form::Pane => (BODY.lh(17.0), 6),
            Form::Reading { .. } => (READ_PROSE.lh(19.0), 8),
        };
        let (to, keyed, typed) = (self.send.clone(), self.send.clone(), self.send.clone());
        let (key, sent) = (self.key.to_owned(), self.key.to_owned());
        let field = text_input(draft, style)
            .key(format!("{}.composer.input", self.key))
            .w_full()
            // A finger's height comes as room over and under the first line, so it stays centred.
            .py(((HIT.of(tokens) - style.line_height) / 2.0).max(0.0))
            .color(colour(tokens.fg))
            .placeholder(self.ghost(&draft.text), colour(tokens.faint))
            .label(if self.hint.is_empty() {
                "Message"
            } else {
                self.hint
            })
            .caret(colour(tokens.accent), a11y::selection(tokens))
            // The Mac's own checker, as the terminal's composer asks it.
            .spellcheck(true)
            .on_edit(move |win: &mut Win| edit(win, pane))
            .on_input_change(move |win: &mut Win, _tx: &mut Tx| {
                lists::swap(win, pane);
                sync(win, pane);
                lists::ask(win, pane, &typed)
            })
            .on_input_paste(move |win: &mut Win, pasted, _: &mut Tx| {
                image::take(win, pasted.image()) || paste::take(win, pane, pasted)
            })
            .on_submit(move |win: &mut Win, tx: &mut Tx| submit(win, tx, pane, &sent, &to))
            .on_input_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
                yd_core::spans::key();
                keys(win, tx, pane, &key, event, &keyed)
            });
        // A run held by a lost approval takes no prompt: say so rather than queued for ever.
        let said = match self.thread.is_some_and(Thread::lost) {
            true => "not sent, a lost approval holds the run",
            false => "queued",
        };
        let queued = self.queued.iter().enumerate().map(|(n, words)| {
            let said = match self.joining {
                (given, true) if n < given => "joins this turn",
                (given, false) if n < given => "read with your next message",
                _ => said,
            };
            let said = text(format!("{said} · {}", line(words, 200)))
                .font(META)
                .color(colour(tokens.faint))
                .truncate()
                .min_w(0.0)
                .grow(1.0);
            let press = |part: &str, face: &'static str, label: &str, edited: bool| {
                let words = (*words).to_owned();
                let key = format!("{}.composer.queued.{n}.{part}", self.key);
                back::press(tokens, key, face)
                    .label(format!("{label}: {}", line(&words, 40)))
                    .on_press(move |win: &mut Win| take_back(win, pane, &words, edited))
            };
            let recall = self.recall.contains(words).then(|| {
                [
                    press("edit", "Edit", "Edit the queued message", true),
                    press("remove", "Remove", "Remove the queued message", false),
                ]
            });
            let recall = recall.into_iter().flatten();
            waiting(row())
                .w_full()
                .gap(10.0)
                .center_y()
                .child(said)
                .children(recall)
        });
        let held = self.held.then(|| self.held_row());
        let stopping = (self.stopping && self.running()).then(|| {
            let said = text("Esc again stops the turn").font(META);
            said.key(format!("{}.composer.stopping", self.key))
                .color(colour(tokens.faint))
        });
        let search = (self.search.as_deref()).map(|s| history::row(tokens, self.key, s));
        let unattached = self.unattached.map(|why| {
            let said = text(why).font(META);
            let said = said.key(format!("{}.composer.unattached", self.key));
            said.color(colour(tokens.faint)).wrap()
        });
        let boxed = self.boxed(field, lines, draft.focused);
        // Incident: with no key of their own the box and its lines were taken for whatever came or
        // went over them, and flew in from its place.
        col()
            .key(format!("{}.composer.under", self.key))
            .w_full()
            .gap(4.0)
            .children(queued)
            .children(held)
            .children(stopping)
            .children(search)
            .children((self.again.as_ref()).map(|edit| again::line(tokens, self.key, pane, edit)))
            .children((self.back).map(|files| back::line(tokens, self.key, pane, files)))
            .children(unattached)
            .children(suggest::held(self.key, self.thread, &draft.text))
            .children(self.handed(&draft.text))
            .children(rewrite::arrived(self.key, pane, self.rewrite, self.thread))
            .child(boxed)
            .children(self.list_marker(draft))
            .children(self.rewrite_marker(&draft.text))
    }

    /// The next item's marker, dim under the box: taken by Tab, Enter or the right arrow, refused
    /// by Esc, Backspace, Delete or the left arrow.
    fn list_marker(&self, draft: &TextEdit) -> Option<El> {
        let refused = self.refused == Some(draft.text.as_str());
        list::marker(self.tokens, self.key, &draft.text, draft.focus).filter(|_| !refused)
    }
    /// The files an `@` word finds, each a press that attaches it; Return takes the first.
    fn finder(&self, draft: &str) -> Option<El> {
        let tokens = self.tokens;
        let word = asking(draft)?;
        let found = self
            .files
            .map(|files| found(files, draft))
            .unwrap_or_default();
        let key = format!("{}.composer.files", self.key);
        if found.is_empty() {
            let none = format!("No file of the project matches @{}", line(word, 60));
            let none = text(none).font(META).color(colour(tokens.faint));
            let list = lists::over(tokens, &key, std::iter::once(none));
            return Some(list.px(8.0));
        }
        let pane = self.pane;
        let rows = found.into_iter().enumerate().map(|(n, path)| {
            row()
                .key(format!("{key}.{n}"))
                .w_full()
                .h(lists::high(tokens))
                .px(8.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .label(format!("Attach {path}"))
                .child(
                    text(line(&path, 120))
                        .font(META)
                        .color(colour(tokens.fg))
                        .truncate(),
                )
                .on_press(move |win: &mut Win| pick(win, pane, &path))
        });
        Some(lists::over(tokens, &key, rows))
    }

    /// The `/` menu, in a thread's own composer.
    fn commands(&self, draft: &str) -> Option<El> {
        let ours = self.send == Send::Prompt;
        ours.then(|| slash::menu(self.tokens, self.key, self.pane, draft))
            .flatten()
    }

    /// What the empty box says: the next prompt Yi offers, else the hint.
    fn ghost(&self, draft: &str) -> &str {
        suggest::line(self.thread, &self.send, draft).unwrap_or(self.hint)
    }

    fn handed(&self, draft: &str) -> Option<El> {
        let ours = self.send == Send::Prompt;
        ours.then(|| rewrite::handed(self.key, self.pane, self.thread, draft))?
    }

    fn rewrite_marker(&self, draft: &str) -> Option<El> {
        let place = (self.tokens, self.key, self.pane);
        let fresh = matches!(self.send, Send::New(_));
        rewrite::marker(place, self.rewrite, self.improve?, draft, fresh)
    }

    /// What a Stop left queued: it says so, and Send sends it.
    fn held_row(&self) -> El {
        let (tokens, pane) = (self.tokens, self.pane);
        let words = "stopped · these wait until you send them";
        waiting(row())
            .key(format!("{}.composer.queued", self.key))
            .gap(8.0)
            .center_y()
            .child(text(words).font(META).color(colour(tokens.faint)))
            .child(
                text("Send")
                    .key(format!("{}.composer.queued.send", self.key))
                    .font(META)
                    .color(colour(tokens.accent))
                    .cursor(Cursor::Pointer)
                    .label("Send the queued prompts")
                    .on_press(move |win: &mut Win| send_queued(win, pane)),
            )
    }

    fn running(&self) -> bool {
        let busy = |t: &Thread| matches!(t.state, State::Running | State::NeedsYou);
        (self.advising || self.thread.is_some_and(busy)) && self.send == Send::Prompt
    }

    /// The model's short name with its effort's, and the mode, as the thread's options name them.
    fn options(&self) -> (Option<(String, Option<String>)>, Option<String>) {
        let fresh = matches!(self.send, Send::New(_));
        let starting = fresh.then_some(self.starting);
        // Invariant: New chat never names the shown thread's setting; an unknown default says so.
        let unknown = |words: &str| (fresh && self.thread.is_some()).then(|| words.to_owned());
        let named = |id: &str, unsaid: &str| {
            (self.thread.and_then(|t| picked(t, id, starting))).or_else(|| unknown(unsaid))
        };
        let effort = self
            .thread
            .and_then(|t| picked(t, "thought_level", starting));
        let effort = effort.map(|effort| mark(&effort).to_owned());
        let model = named("model", "Default model").map(|model| (short(&model).to_owned(), effort));
        (model, named("mode", "Default mode"))
    }

    /// A chip whose press opens the picker of the options `ids`.
    fn menu(&self, face: El, part: &'static str, ids: &'static [&'static str]) -> El {
        let (pane, fresh) = (self.pane, matches!(self.send, Send::New(_)));
        let anchor = format!("{}.composer.{part}", self.key);
        let open = anchor.clone();
        yd_ui::kit::button::finger(face, self.tokens)
            .key(anchor)
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                picker(win, tx, pane, ids, open.clone(), fresh)
            })
    }

    /// The plus button, at the row's start: its press opens [`actions`].
    fn plus(&self) -> El {
        let tokens = self.tokens;
        let (pane, fresh) = (self.pane, matches!(self.send, Send::New(_)));
        let anchor = format!("{}.composer.plus", self.key);
        let open = anchor.clone();
        let side = HIT.of(tokens).max(22.0);
        row()
            .key(anchor)
            .size(side, side)
            .center()
            .radius(RADIUS_BUTTON.of(tokens))
            .cursor(Cursor::Pointer)
            .press(colour(PRESS.of(tokens)))
            .label("Attach, permission mode and view")
            .child(glyph(&PLUS, 14.0, tokens.dim))
            .on_press(move |win: &mut Win, tx: &mut Tx| act(win, tx, pane, &open, fresh))
    }

    /// Puts the keyboard away: shown on a touch screen while the box has it. At the far end from
    /// Send, so a miss sends nothing.
    fn hide(&self) -> El {
        let tokens = self.tokens;
        let button = row()
            .key(format!("{}.composer.hide", self.key))
            .size(line_hit(tokens), HIT.of(tokens))
            .center()
            .radius(RADIUS_BUTTON.of(tokens))
            .press(colour(PRESS.of(tokens)))
            .child(glyph(&HIDE, 15.0, tokens.dim));
        hides_keyboard(button)
    }

    /// A reading-size chip: 11.5 dim on 22, after the icon `lead`.
    fn reading_chip(&self, words: String, lead: Option<&'static Icon>) -> El {
        let tokens = self.tokens;
        row()
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(5.0)
            .fill(colour(tokens.raised))
            .children(lead.map(|drawing| glyph(drawing, 11.0, tokens.dim)))
            .child(text(words).font(CHIP).color(colour(tokens.dim)))
    }

    /// Send, or stop while the thread's turn runs; `side` square with `radius` corners.
    fn button(&self, side: f32, radius: f32) -> El {
        let tokens = self.tokens;
        let pane = self.pane;
        // A phone has no Return that sends: words written while a turn runs are sent by its one
        // button, which stops the turn again once the box is empty.
        let drafted = self
            .draft
            .is_some_and(|draft| !draft.text.trim().is_empty());
        let running = self.running() && !(drafted && HIT.of(tokens) > 0.0);
        let face = if running {
            el().size(8.0, 8.0).radius(1.5).fill(colour(tokens.fg))
        } else {
            glyph(&SEND, 14.0, tokens.fg)
        };
        let to = self.send.clone();
        let key = self.key.to_owned();
        let side = side.max(HIT.of(tokens));
        row()
            .key(format!("{}.composer.send", self.key))
            .size(side, side)
            .center()
            .radius(radius)
            .fill(colour(tokens.raised))
            .cursor(Cursor::Pointer)
            .label(if running { "Stop" } else { "Send" })
            .child(face)
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                if running {
                    stop(win, pane)
                } else {
                    submit(win, tx, pane, &key, &to)
                }
            })
    }

    fn chips(&self) -> El {
        let tokens = self.tokens;
        let hit = HIT.of(tokens);
        let model = self.options().0.map(|(name, effort)| {
            let mark = effort.map(|effort| text(effort).font(LABEL).color(colour(tokens.faint)));
            let face = chip(tokens, Chip::Plain, &name, None, false).children(mark);
            self.menu(face, "model", MODEL).shrink().min_w(hit)
        });
        row()
            .w_full()
            .h(hit.max(22.0))
            .gap(4.0)
            .center_y()
            .child(self.plus())
            .children(model)
            .child(spacer())
            .child(self.button(22.0, RADIUS_BUTTON.of(tokens)))
    }

    /// The pane's row at reading size: the plus and its menu, the model's short name, send. The
    /// mode is in the menu, so a phone and a Mac window draw New chat's row alike.
    fn reading_chips(&self) -> El {
        let tokens = self.tokens;
        let model = self.options().0.map(|(name, effort)| {
            let mark = effort.map(|effort| text(effort).font(CHIP).color(colour(tokens.faint)));
            let face = self.reading_chip(name, None).children(mark);
            self.menu(face, "model", MODEL)
        });
        row()
            .w_full()
            .h(28.0)
            .gap(6.0)
            .center_y()
            .child(self.plus())
            .children(model)
            .child(spacer())
            .child(self.button(28.0, 8.0).ml(4.0))
    }
}
