//! The card `/secret <name>` opens over the box: a masked field whose value goes to the keychain of
//! the machine Yi runs on, and is in no draft, note or copy here.

use rune::{El, Key, KeyEvent, TextEdit, Tx, row, text, text_input};
use yd_core::command::table::Route;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::msg::Msg;
use yd_core::reduce::state::{Given, Secret};
use yd_core::reduce::step::commands::{SECRET_ASK, SECRET_DROP, SECRET_KEEP};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_core::wire::request::{SecretName, host_header};
use yd_ui::a11y;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{LABEL, META, colour};
use yd_ui::theme::scale::{HIT, LINE_MENU};
use yd_ui::win::{Hub, Win, dispatch, field as field_of};

use super::back::press;
use super::lists;

const FIELD: &str = "secret";

/// The secret this pane's field was typed for. The windows share the card and each has a field
/// of its own, so another window may have closed the card or asked for another name since.
#[derive(Default)]
struct Typed(Option<(ThreadId, SecretName)>);

fn asked(hub: &Hub) -> Option<(ThreadId, SecretName)> {
    let secret = hub.model.wire.secret.as_ref();
    secret.map(|secret| (secret.thread.clone(), secret.name.clone()))
}

/// Empties each field typed for a secret that is no longer the one asked for.
pub(crate) fn forget(win: &mut Win) {
    let Ok(asked) = win.hub.try_borrow().map(|hub| asked(&hub)) else {
        return;
    };
    let Win { edits, local, .. } = win;
    edits.retain(|(pane, field), _| {
        let of = local.get::<Typed>(*pane).and_then(|typed| typed.0.as_ref());
        *field != FIELD || of == asked.as_ref()
    });
}

fn edit(win: &mut Win, pane: PaneId) -> &mut TextEdit {
    forget(win);
    let asked = win.hub.try_borrow().ok().and_then(|hub| asked(&hub));
    if let Some(typed) = win.local.get_mut::<Typed>(Some(pane)) {
        typed.0 = asked;
    }
    let held = win.edits.entry(field_of(pane, FIELD));
    held.or_insert_with(|| TextEdit::new("").secure())
}

fn tell(win: &mut Win, pane: PaneId, command: yd_core::ids::CommandId, words: String) {
    if let Some(run) = super::thread_run(win, pane, command, Some(words)) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

/// Opens the card for `name`, empty whatever a card before it was left with.
pub(super) fn open(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, name: &str) {
    win.edits.remove(&field_of(pane, FIELD));
    tell(win, pane, SECRET_ASK, name.trim().to_owned());
    super::let_go(win, pane);
    tx.focus_when_shown(format!("{key}.composer.secret.input"), false);
}

/// Sends the value and empties the field, which has the keyboard again once it is refused.
fn keep(win: &mut Win, tx: &mut Tx, pane: PaneId, input: &str) {
    let value = edit(win, pane).text.trim().to_owned();
    win.edits.remove(&field_of(pane, FIELD));
    tell(win, pane, SECRET_KEEP, value);
    tx.focus_when_shown(input.to_owned(), false);
}

fn cancel(win: &mut Win, pane: PaneId) {
    tell(win, pane, SECRET_DROP, String::new());
    forget(win);
}

/// Who gets the value, and that the model does not.
fn goes(secret: &Secret, place: &str) -> String {
    let name = secret.name.as_str();
    match host_header(name).0 {
        Some(to) => format!(
            "Only {to} receives it. It is kept in the keychain of {place}. The model writes {{{{secret:{name}}}}} and never sees the value; you are asked before its first use."
        ),
        None => format!(
            "It is kept in the keychain of {place} and passed to a contained command that needs it, never to a model."
        ),
    }
}

/// What the card draws: the secret asked for, what this window's field holds, and the machine.
pub struct Card<'a> {
    secret: &'a Secret,
    typed: Option<&'a TextEdit>,
    place: &'a str,
}

/// The card in `thread`, while one of its secrets is asked for.
pub(crate) fn standing<'a>(pane: &PaneCx<'a>, thread: Option<&Thread>) -> Option<Card<'a>> {
    let secret = pane.hub.model.wire.secret.as_ref()?;
    let typed = |edits: &'a yd_ui::win::Edits| edits.get(&field_of(pane.pane, FIELD));
    (secret.thread == thread?.id).then(|| Card {
        secret,
        typed: pane.edits.and_then(typed),
        place: crate::far::place(&pane.hub.model),
    })
}

pub(super) fn card(tokens: &Tokens, key: &str, pane: PaneId, card: &Card<'_>) -> El {
    let Card {
        secret,
        typed,
        place,
    } = card;
    let key = format!("{key}.composer.secret");
    let blank = TextEdit::new("").secure();
    let name = secret.name.as_str();
    let high = HIT.of(tokens).max(30.0);
    let input = format!("{key}.input");
    let (entered, pressed) = (input.clone(), input.clone());
    let sent = matches!(secret.state, Given::Sent(_));
    let field = text_input(typed.unwrap_or(&blank), LABEL)
        .single_line()
        .key(input)
        .grow(1.0)
        .min_w(0.0)
        .py((high - LABEL.line_height) / 2.0)
        .color(colour(tokens.fg))
        .placeholder("Paste or type the value", colour(tokens.faint))
        .label(format!("The value of {name}, hidden"))
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .spellcheck(false)
        .on_edit(move |win: &mut Win| edit(win, pane))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
            match event.key {
                Key::Enter => keep(win, tx, pane, &entered),
                Key::Escape => cancel(win, pane),
                _ => return false,
            }
            true
        })
        // Refused here, since the one-line field would join a key's lines with spaces.
        .on_input_paste(move |win: &mut Win, pasted, _| {
            let several = pasted.text().trim().contains(['\n', '\r']);
            if several {
                tell(win, pane, SECRET_KEEP, pasted.text().to_owned());
            }
            several
        })
        .secure();
    let field = row()
        .w_full()
        .px(10.0)
        .radius(8.0)
        .center_y()
        .border(1.0, colour(LINE_MENU.of(tokens)))
        .child(field);
    let ink = if sent { tokens.dim } else { tokens.need };
    let said = secret.state.said().map(|said| (said, ink));
    let act = |part: &str, words: &'static str| {
        press(tokens, format!("{key}.{part}"), words).min_h(HIT.of(tokens))
    };
    let keeps = (!sent).then(|| {
        act("keep", "Keep")
            .on_press(move |win: &mut Win, tx: &mut Tx| keep(win, tx, pane, &pressed))
    });
    let drops = act("cancel", "Cancel").on_press(move |win: &mut Win| cancel(win, pane));
    let buttons = row().gap(16.0).center_y().children(keeps);
    let said_high = if said.is_some() {
        META.line_height + 6.0
    } else {
        0.0
    };
    let field_high = if sent { 0.0 } else { high + 6.0 };
    let fields = said_high + field_high;
    let goes = text(goes(secret, place)).font(META);
    let goes = goes.color(colour(tokens.dim)).wrap();
    lists::card(tokens, &key, format!("Add a secret · {name}"), fields)
        .child(lists::rolls(format!("{key}.goes"), vec![goes]))
        .children((!sent).then_some(field))
        .children(said.map(|(said, ink)| {
            let said = text(said).key(format!("{key}.said")).font(META);
            said.color(colour(ink)).wrap()
        }))
        .child(buttons.child(drops))
}

/// The mockup's chat asked for a value; what is typed is only dots.
pub(crate) fn scene(hub: &mut Hub) {
    crate::chat::pane::scenes::mockup(hub);
    let wire = &mut hub.model.wire;
    let thread = wire.threads.keys().next().cloned();
    let name = SecretName::parse("github.token");
    if let (Some(thread), Ok(name)) = (thread, name) {
        let why = "the keychain is locked".to_owned();
        wire.secret = Some(Secret {
            thread,
            name,
            state: Given::Refused(why),
        });
    }
}
