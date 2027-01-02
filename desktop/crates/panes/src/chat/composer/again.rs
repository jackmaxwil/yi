//! A sent message written again: its words go back in the box, and Send takes the conversation
//! back to before it and sends the new ones there. Nothing changes until then.

use std::collections::BTreeMap;

use rune::{El, Tx, col, row, text};
use yd_core::address::attach::{ATTACHED, AttachMsg, MAX_ATTACHED, over};
use yd_core::address::thing::{Inline, Thing};
use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::{EntryId, PaneId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::{PROMPT_AGAIN, message_address};
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::Message;
use yd_core::tokens::Tokens;
use yd_core::wire::request::RequestId;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::touch;
use yd_ui::win::{Hub, Win, dispatch};

use crate::chat::composer::back::press;
use crate::chat::pane::{acts, shown};

/// The message a pane's box writes again, of each session it shows.
#[derive(Default)]
struct Edits(BTreeMap<(PaneId, ThreadId), Edit>);

struct Edit {
    entry: EntryId,
    /// The newest stored entry as the edit began: another one since means that the conversation
    /// went on, on this machine or another.
    newest: Option<EntryId>,
    /// The message's own pictures, and once sent what was attached to it: never in the list
    /// that every chat's next prompt takes from.
    pictures: Vec<Thing>,
    /// The box as it was, put back when the edit is cancelled or sent.
    draft: String,
    attached: Vec<Thing>,
    /// The request that carries it out, and the words sent, until the server answers.
    sent: Option<(RequestId, String)>,
}

fn newest(thread: &Thread) -> Option<EntryId> {
    let mut messages = thread.transcript.messages.iter().rev();
    messages.find_map(|message| message.entry.clone())
}

/// Why `message` of `thread` cannot be written again now; none when it can.
pub(crate) fn refusal(busy: bool, message: &Message) -> Option<&'static str> {
    match (busy, &message.entry) {
        (true, _) => Some("Wait for the turn to end, then edit this message"),
        (false, None) => Some("This message is not saved yet"),
        (false, Some(_)) => None,
    }
}

/// The words a stored prompt was typed as, and the pictures it carries, each under the name it
/// was attached by; the number is of the pictures that cannot be sent again.
fn stored(message: &Message, words: String) -> (String, Vec<Thing>, usize) {
    let entry = message.entry.as_ref().map_or("", EntryId::as_str);
    let pictures = message.pictures();
    // The prompt named each picture on a line of its own after the words typed.
    let (mut words, mut names) = (words, Vec::new());
    while names.len() < pictures.len() {
        let end = words.trim_end();
        let (before, last) = end.rsplit_once('\n').unwrap_or(("", end));
        let Some(name) = last.strip_prefix(ATTACHED) else {
            break;
        };
        names.push(name.to_owned());
        words = before.trim_end().to_owned();
    }
    names.reverse();
    let total = pictures.len();
    let named = pictures.into_iter().enumerate().take(MAX_ATTACHED);
    let things = named.filter_map(|(n, picture)| {
        let label = names.get(n).cloned();
        let label = label.unwrap_or_else(|| format!("Picture {}", n.saturating_add(1)));
        Some(Thing {
            address: Address::new(Kind::File, format!("{entry}.{n}/{label}")).ok()?,
            label,
            excerpt: None,
            image: Some(Inline::new(picture.mime, picture.data.to_owned()).ok()?),
        })
    });
    let things: Vec<Thing> = things.collect();
    let lost = total.saturating_sub(things.len());
    (words, things, lost)
}

/// Attaches those of `things` that are not attached: what another chat attached stays.
fn attach(win: &mut Win, things: Vec<Thing>) {
    for thing in things {
        let has = win.hub.try_borrow().ok();
        let has = has.is_some_and(|hub| hub.model.attached.number(&thing.address).is_some());
        if !has {
            dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
        }
    }
}

/// Puts the message `entry` of the pane's thread in its box to be written again, or says over
/// the box why it cannot be.
pub(crate) fn begin(win: &mut Win, tx: &mut Tx, pane: PaneId, at: usize) {
    let draft = super::edit(win, pane).text.clone();
    let read = {
        let Ok(hub) = win.hub.try_borrow() else {
            return;
        };
        let Some(thread) = shown(&hub, pane) else {
            return;
        };
        let Some(message) = thread.transcript.messages.get(at) else {
            return;
        };
        let words = message.said().map(|said| acts::words(&said, false));
        if standing(&hub, pane, Some(thread)).is_some_and(|(sent, _)| sent) {
            return;
        }
        match (
            refusal(hub.model.wire.busy(&thread.id), message),
            &message.entry,
            words,
        ) {
            (None, Some(entry), Some(words)) => Ok((
                thread.id.clone(),
                Edit {
                    entry: entry.clone(),
                    newest: newest(thread),
                    pictures: Vec::new(),
                    draft,
                    attached: hub.model.attached.things.clone(),
                    sent: None,
                },
                stored(message, words),
            )),
            (why, ..) => Err(why.unwrap_or("This message has no words to edit")),
        }
    };
    let (thread, mut edit, (words, pictures, lost)) = match read {
        Ok(read) => read,
        Err(why) => return super::note(win, pane, Some(why.to_owned())),
    };
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(edits) = hub.panes.get_mut::<Edits>(None)
    {
        edit.pictures = pictures;
        // Another message picked while one is edited: the box from before both is the one kept.
        let was = edits.0.remove(&(pane, thread.clone()));
        let edit = match was {
            Some(was) => Edit {
                draft: was.draft,
                attached: was.attached,
                ..edit
            },
            None => edit,
        };
        edits.0.insert((pane, thread), edit);
    }
    dispatch(win, Msg::Attach(AttachMsg::Clear));
    super::begin(win, tx, pane, &words);
    let said = match lost {
        0 => None,
        1 => Some("One picture of this message cannot be sent again".to_owned()),
        n => Some(format!("{n} pictures of this message cannot be sent again")),
    };
    super::note(win, pane, said);
}

/// The thread the pane shows, when its box writes one of its messages again, and whether that is
/// on its way.
fn editing(win: &Win, pane: PaneId) -> Option<(ThreadId, bool)> {
    let hub = win.hub.try_borrow().ok()?;
    let thread = shown(&hub, pane)?;
    let (sent, _) = standing(&hub, pane, Some(thread))?;
    Some((thread.id.clone(), sent))
}

fn take(win: &mut Win, pane: PaneId, thread: &ThreadId) -> Option<Edit> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    let edits = hub.panes.get_mut::<Edits>(None)?;
    edits.0.remove(&(pane, thread.clone()))
}

/// Ends the edit with the box as it was before it; false when there is none. One on its way is
/// the server's to answer: ended here it would be sent all the same, or its words lost.
pub(super) fn cancel(win: &mut Win, pane: PaneId) -> bool {
    let edit = match editing(win, pane) {
        None => return false,
        Some((_, true)) => return true,
        Some((thread, false)) => take(win, pane, &thread),
    };
    let Some(edit) = edit else {
        return false;
    };
    super::put(win, pane, edit.draft);
    super::sync(win, pane);
    attach(win, edit.attached);
    true
}

/// Why an edit is not sent.
enum Unsent {
    /// Said over the box, where the words stay.
    Stays(String),
    /// The message is gone from the conversation: the words are a new prompt's again.
    Gone,
    /// Nothing was written, or the edit is on its way already.
    Nothing,
}

/// Marks the edit of `thread` as sent and gives what the command is aimed at.
fn ready(hub: &mut Hub, pane: PaneId, id: &ThreadId, words: &str) -> Result<Address, Unsent> {
    let wire = &hub.model.wire;
    let edits = hub.panes.get_mut::<Edits>(None);
    let edit = edits.and_then(|edits| edits.0.get_mut(&(pane, id.clone())));
    let (Some(edit), Some(thread)) = (edit, wire.threads.get(id)) else {
        return Err(Unsent::Nothing);
    };
    let more = &mut hub.model.attached.things;
    let things = edit.pictures.len().saturating_add(more.len());
    if edit.sent.is_some() || (words.is_empty() && things == 0) {
        return Err(Unsent::Nothing);
    }
    let stays = |why: &str| Err(Unsent::Stays(format!("Not sent: {why}")));
    if things > MAX_ATTACHED {
        return stays("a message takes twelve attached things at most");
    }
    if let Some(why) = over(words, edit.pictures.iter().chain(more.iter())) {
        return Err(Unsent::Stays(why));
    }
    if wire.offline() {
        return stays("the host does not answer");
    }
    if wire.busy(id) {
        return stays("wait for the turn to end");
    }
    let mut entries = thread.transcript.messages.iter();
    if !entries.any(|message| message.entry.as_ref() == Some(&edit.entry)) {
        return Err(Unsent::Gone);
    }
    let last = newest(thread);
    if last != edit.newest {
        edit.newest = last;
        return stays(
            "this conversation went on while you edited. Send again to go back all the same",
        );
    }
    let address = message_address(id, &edit.entry);
    let address = address.map_err(|why| Unsent::Stays(format!("Not sent: {why}")))?;
    edit.sent = Some((wire.ticket(), words.to_owned()));
    // The command sends what is attached; the edit keeps it too, for a refusal.
    edit.pictures.append(more);
    more.clone_from(&edit.pictures);
    Ok(address)
}

/// Return or Send while a message is written again: true when the edit took it.
pub(super) fn submitted(win: &mut Win, pane: PaneId) -> bool {
    let Some((thread, _)) = editing(win, pane) else {
        return false;
    };
    let words = super::edit(win, pane).text.trim().to_owned();
    let words = super::paste::expand(win, pane, &words);
    let ready = match win.hub.try_borrow_mut() {
        Ok(mut hub) => ready(&mut hub, pane, &thread, &words),
        Err(_) => return true,
    };
    match ready {
        Ok(address) => {
            super::note(win, pane, None);
            let run = Run {
                command: PROMPT_AGAIN,
                target: Target::Thing(address),
                text: Some(words),
            };
            dispatch(win, Msg::Command(Route::Wire, run));
            dispatch(win, Msg::Attach(AttachMsg::Clear));
        }
        Err(Unsent::Stays(why)) => super::note(win, pane, Some(why)),
        Err(Unsent::Gone) => {
            if let Some(edit) = take(win, pane, &thread) {
                attach(win, edit.pictures);
                attach(win, edit.attached);
                super::put(win, pane, joined(&words, &edit.draft));
                super::sync(win, pane);
            }
            let why = "That message is no longer in this conversation. Send adds your words at \
                       its end";
            super::note(win, pane, Some(why.to_owned()));
        }
        Err(Unsent::Nothing) => {}
    }
    true
}

/// `words`, and under them the draft they took the place of, when it held any.
fn joined(words: &str, draft: &str) -> String {
    match draft.trim().is_empty() {
        true => words.to_owned(),
        false => format!("{words}\n\n{draft}"),
    }
}

/// Ends each edit whose rewind the server answered: the new words are on their way and the box is
/// what it was before; a refusal is said over the box, which keeps them. True when one ended.
pub(crate) fn tick(win: &mut Win) -> bool {
    let over: Vec<(PaneId, ThreadId, Option<String>)> = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        let wire = &hub.model.wire;
        let edits = hub.panes.get::<Edits>(None).into_iter();
        edits
            .flat_map(|edits| &edits.0)
            .filter_map(|((pane, thread), edit)| {
                let (ticket, _) = edit.sent.as_ref().filter(|(at, _)| !wire.waits(at))?;
                let why = wire.failed(ticket).map(|failure| {
                    let why = super::reason(&failure.why);
                    format!("Not sent: {}", why.as_deref().unwrap_or(super::back::LEFT))
                });
                // A window draws the box of the session it shows: another session's waits for it.
                let here = shown(&hub, *pane).is_some_and(|now| now.id == *thread);
                here.then(|| (*pane, thread.clone(), why))
            })
            .collect()
    };
    for (pane, thread, why) in &over {
        if let Some(why) = why {
            if let Ok(mut hub) = win.hub.try_borrow_mut()
                && let Some(edits) = hub.panes.get_mut::<Edits>(None)
                && let Some(edit) = edits.0.get_mut(&(*pane, thread.clone()))
            {
                edit.sent = None;
            }
            super::note(win, *pane, Some(why.clone()));
            continue;
        }
        let Some(edit) = take(win, *pane, thread) else {
            continue;
        };
        let now = super::edit(win, *pane).text.clone();
        let sent = edit.sent.map(|(_, words)| words).unwrap_or_default();
        let sent = super::paste::expand(win, *pane, now.trim()) == sent;
        super::put(
            win,
            *pane,
            if sent {
                edit.draft
            } else {
                joined(&now, &edit.draft)
            },
        );
        super::sync(win, *pane);
        attach(win, edit.attached);
    }
    !over.is_empty()
}

/// Where the edit of the pane's thread stands: none when its box writes none, else whether it is
/// on its way, and the names of what it carries.
pub(crate) fn standing(
    hub: &Hub,
    pane: PaneId,
    thread: Option<&Thread>,
) -> Option<(bool, Vec<String>)> {
    let edits = hub.panes.get::<Edits>(None)?;
    let edit = edits.0.get(&(pane, thread?.id.clone()))?;
    let names = edit.pictures.iter().map(|thing| thing.label.clone());
    Some((edit.sent.is_some(), names.collect()))
}

/// Takes the picture at `at` off the message being written again.
fn without(win: &mut Win, pane: PaneId, at: usize) {
    let Some((thread, false)) = editing(win, pane) else {
        return;
    };
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(edits) = hub.panes.get_mut::<Edits>(None)
        && let Some(edit) = edits.0.get_mut(&(pane, thread))
        && at < edit.pictures.len()
    {
        edit.pictures.remove(at);
    }
}

/// The line over the box while it writes a sent message again, and the way out of it.
pub(super) fn line(
    tokens: &Tokens,
    key: &str,
    pane: PaneId,
    (sent, pictures): &(bool, Vec<String>),
) -> El {
    let words = match (sent, touch(tokens)) {
        (true, _) => "Going back to send it",
        // One line of a phone, beside Cancel.
        (_, true) => "Editing. Send replaces what follows; files stay",
        _ => "Editing a sent message. Send goes back to before it; files stay as they are",
    };
    let said = text(words).font(META).color(colour(tokens.dim)).wrap();
    let out = (!sent).then(|| {
        press(tokens, format!("{key}.composer.again.cancel"), "Cancel")
            .label("Cancel the edit")
            .on_press(move |win: &mut Win| {
                cancel(win, pane);
            })
    });
    let line = row()
        .key(format!("{key}.composer.again"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(said.grow(1.0).min_w(0.0))
        .children(out);
    let pictures = pictures.iter().enumerate().map(|(at, name)| {
        let key = format!("{key}.composer.again.picture.{at}");
        press(tokens, key, &format!("{name} ×"))
            .label(format!("Remove {name}"))
            .on_press(move |win: &mut Win| without(win, pane, at))
    });
    let pictures: Vec<El> = pictures.collect();
    let pictures = (!pictures.is_empty()).then(|| row().flex_wrap().gap(14.0).children(pictures));
    col().w_full().gap(2.0).child(line).children(pictures)
}

/// The mockup's chat at rest with its last prompt in the box to be written again.
pub(crate) fn scene(hub: &mut Hub) {
    crate::chat::pane::scenes::drafted(
        hub,
        "Uploads can be hammered. Add a rate limit of 60 a minute to POST /upload.",
    );
    let Hub { model, panes, .. } = hub;
    let edits = panes.get_mut::<Edits>(None);
    let (Some(thread), Some(edits)) = (model.wire.threads.values_mut().next(), edits) else {
        return;
    };
    thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
    let chat = (model.grid.panes.iter()).find(|pane| pane.kind == PaneKind::Chat);
    // The narrow shell draws its grid's chat, a scene of the pane alone one of its own.
    for pane in chat.map(|chat| chat.id).into_iter().chain([SCENE_PANE]) {
        let edit = Edit {
            entry: EntryId::new("prompt"),
            newest: None,
            pictures: Vec::new(),
            draft: String::new(),
            attached: Vec::new(),
            sent: None,
        };
        edits.0.insert((pane, thread.id.clone()), edit);
    }
}
