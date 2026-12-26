//! The card `/secret <name>` opens over the box: a masked field whose value goes to the keychain of
//! the machine Yi runs on, and is in no draft, note or copy here.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, text, text_input};
use yd_core::command::table::Route;
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::state::{Given, Secret};
use yd_core::reduce::step::commands::{SECRET_ASK, SECRET_DROP, SECRET_KEEP};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_core::wire::request::{SecretName, host_header};
use yd_ui::a11y;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, LABEL, META, colour};
use yd_ui::theme::scale::{HIT, LINE_MENU, SEMIBOLD};
use yd_ui::win::{Win, dispatch, field as field_of};

use super::back::press;

const FIELD: &str = "secret";

fn edit(win: &mut Win, pane: PaneId) -> &mut TextEdit {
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
    win.edits.retain(|(_, field), _| *field != FIELD);
    tell(win, pane, SECRET_ASK, name.trim().to_owned());
    super::let_go(win, pane);
    tx.focus_when_shown(format!("{key}.composer.secret.input"), false);
}

/// Sends the value and empties the field: a refused one is given again, never kept for that.
fn keep(win: &mut Win, pane: PaneId) {
    let value = edit(win, pane).text.trim().to_owned();
    win.edits.remove(&field_of(pane, FIELD));
    tell(win, pane, SECRET_KEEP, value);
}

fn cancel(win: &mut Win, pane: PaneId) {
    win.edits.remove(&field_of(pane, FIELD));
    tell(win, pane, SECRET_DROP, String::new());
}

/// Who gets the value, and that the model does not.
fn goes(secret: &Secret, host: Option<&str>) -> String {
    let name = secret.name.as_str();
    let place = host.map_or_else(|| "this machine".to_owned(), str::to_owned);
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
    host: Option<&'a str>,
}

/// The card in `thread`, while one of its secrets is asked for.
pub(crate) fn standing<'a>(pane: &PaneCx<'a>, thread: Option<&Thread>) -> Option<Card<'a>> {
    let secret = pane.hub.model.wire.secret.as_ref()?;
    let typed = |edits: &'a yd_ui::win::Edits| edits.get(&field_of(pane.pane, FIELD));
    (secret.thread == thread?.id).then(|| Card {
        secret,
        typed: pane.edits.and_then(typed),
        host: crate::far::host(&pane.hub.model),
    })
}

pub(super) fn card(tokens: &Tokens, key: &str, pane: PaneId, card: &Card<'_>) -> El {
    let Card {
        secret,
        typed,
        host,
    } = card;
    let key = format!("{key}.composer.secret");
    let blank = TextEdit::new("").secure();
    let name = secret.name.as_str();
    let bold = rune::TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let sent = secret.state == Given::Sent;
    let field = text_input(typed.unwrap_or(&blank), LABEL)
        .single_line()
        .key(format!("{key}.input"))
        .grow(1.0)
        .min_w(0.0)
        .py((HIT.of(tokens).max(30.0) - LABEL.line_height) / 2.0)
        .color(colour(tokens.fg))
        .placeholder("Paste or type the value", colour(tokens.faint))
        .label(format!("The value of {name}, hidden"))
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .spellcheck(false)
        .on_edit(move |win: &mut Win| edit(win, pane))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            match event.key {
                Key::Enter => keep(win, pane),
                Key::Escape => cancel(win, pane),
                _ => return false,
            }
            true
        })
        .secure();
    let field = row()
        .w_full()
        .px(10.0)
        .radius(8.0)
        .center_y()
        .border(1.0, colour(LINE_MENU.of(tokens)))
        .child(field);
    let said = match &secret.state {
        Given::Typing => None,
        Given::Sent => Some(("Keeping it…".to_owned(), tokens.dim)),
        Given::Refused(why) => Some((format!("Not kept: {why}"), tokens.need)),
    };
    let act = |part: &str, words: &'static str, go: fn(&mut Win, PaneId)| {
        press(tokens, format!("{key}.{part}"), words)
            .min_h(HIT.of(tokens))
            .on_press(move |win: &mut Win| go(win, pane))
    };
    let keeps = (!sent).then(|| act("keep", "Keep", keep));
    let buttons = row().gap(16.0).center_y().children(keeps);
    col()
        .key(key.clone())
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(colour(tokens.raised))
        .child(
            text(format!("Add a secret · {name}"))
                .font(bold)
                .color(colour(tokens.fg))
                .wrap(),
        )
        .child(
            text(goes(secret, *host))
                .font(META)
                .color(colour(tokens.dim))
                .wrap(),
        )
        .children((!sent).then_some(field))
        .children(said.map(|(said, ink)| {
            let said = text(said).key(format!("{key}.said")).font(META);
            said.color(colour(ink)).wrap()
        }))
        .child(buttons.child(act("cancel", "Cancel", cancel)))
}

/// The mockup's chat asked for a value; what is typed is only dots.
pub(crate) fn scene(hub: &mut yd_ui::win::Hub) {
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
