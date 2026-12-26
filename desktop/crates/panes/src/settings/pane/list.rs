//! A list setting opened under its row: each entry with what takes it away, and a field to add
//! one. A table is typed whole, as its JSON.

use rune::{
    Autocapitalize, Cursor, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, row, text, text_input,
};
use yd_core::ids::{PaneId, SettingKey};
use yd_core::settings::schema::{Control, Setting};
use yd_core::settings::store::value::listed;
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs::X;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::kit::icons::{RAISE, glyph};
use yd_ui::theme::look::{CODE, LABEL, colour};
use yd_ui::theme::scale::{HIT, HOVER_QUIET, RADIUS_CHIP};
use yd_ui::win::Win;

use super::act::{self, Entry};
use super::state::Part;

/// Whether the order of `key`'s entries means something: what is tried first, or a program and
/// its arguments.
fn ordered(key: &SettingKey) -> bool {
    let key = key.as_str();
    matches!(key, "routing.order" | "lanes.land" | "console.projectOrder") || key.ends_with(".args")
}

/// What an entry of `key` is, as the field that adds one says it.
fn asks(key: &SettingKey) -> &'static str {
    match key.as_str() {
        "routing.order" | "routing.only" => "Add a provider, such as DeepInfra",
        "permissions.allow" => "Add a call, such as bash cargo test*",
        "permissions.allowWrite" | "console.projectOrder" => "Add a folder",
        "sandbox.egress" => "Add a host, such as example.com",
        "skills.global" => "Add a skill",
        "lanes.land" => "Add the program, then each argument",
        _ => "Add an entry",
    }
}

/// A finger's size on a phone; a pointer's on a Mac.
fn side(tokens: &Tokens) -> f32 {
    HIT.of(tokens).max(22.0)
}

fn button(tokens: &Tokens, key: String, label: String, icon: &'static Icon) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .size(side(tokens), side(tokens))
        .center()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .child(glyph(icon, 11.0, tokens.dim))
}

fn word(tokens: &Tokens, key: String, words: &str) -> El {
    let word = chip(tokens, Chip::Plain, words, None, false).key(key);
    word.h(HIT.of(tokens).max(19.0))
}

/// One entry, whole however long it is: a command cut short would hide what it allows.
fn entry(tokens: &Tokens, pane: PaneId, key: &str, setting: &Setting, at: Entry) -> El {
    let raise = (at.0 > 0 && ordered(&setting.key)).then(|| {
        let (skey, at) = (setting.key.clone(), at.clone());
        let label = format!("Move {} up", at.1);
        button(tokens, format!("{key}.raise.{}", at.0), label, &RAISE)
            .on_press(move |win: &mut Win| act::raise(win, pane, &skey, &at))
    });
    let drop = {
        let (skey, at) = (setting.key.clone(), at.clone());
        let label = format!("Remove {}", at.1);
        button(tokens, format!("{key}.remove.{}", at.0), label, &X)
            .on_press(move |win: &mut Win| act::remove(win, pane, &skey, &at))
    };
    row()
        .key(format!("{key}.entry.{}", at.0))
        .w_full()
        .min_h(side(tokens))
        .gap(4.0)
        .center_y()
        .child(
            text(at.1)
                .font(LABEL.family(CODE))
                .color(colour(tokens.fg))
                .wrap_anywhere()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(raise)
        .child(drop)
}

/// What is under the row while its list is open. `key` is the row's control's.
pub fn editor(tokens: &Tokens, pane: PaneId, key: &str, setting: &Setting, edit: &TextEdit) -> El {
    let list = setting.control == Control::List;
    let (hint, go) = match list {
        true => (asks(&setting.key), "Add"),
        false => ("Its JSON", "Save"),
    };
    let entries = listed(setting).filter(|_| list).unwrap_or_default();
    let entries = entries.into_iter().enumerate();
    let (typed, pressed) = (setting.key.clone(), setting.key.clone());
    let shut = setting.key.clone();
    let field = text_input(edit, LABEL.family(CODE))
        .key(format!("{key}.add"))
        .label(hint)
        .placeholder(hint, colour(tokens.faint))
        .grow(1.0)
        .min_w(0.0)
        .min_h(side(tokens))
        .px(6.0)
        .py((side(tokens) - LABEL.line_height) / 2.0)
        .radius(5.0)
        .fill(colour(tokens.raised))
        .color(colour(tokens.fg))
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .autofocus()
        .autocapitalize(Autocapitalize::None)
        .autocorrect(false)
        .on_edit(move |win: &mut Win| act::field(win, pane, Part::Row))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            match event.key {
                Key::Enter => act::commit(win, pane, &typed),
                Key::Escape => act::cancel(win, pane),
                _ => return false,
            }
            true
        });
    let foot = row()
        .w_full()
        .gap(6.0)
        .child(field)
        .child(
            word(tokens, format!("{key}.go"), go)
                .on_press(move |win: &mut Win| act::commit(win, pane, &pressed)),
        )
        .child(
            word(tokens, format!("{key}.done"), "Done")
                .on_press(move |win: &mut Win| act::done(win, pane, &shut)),
        );
    col()
        .key(format!("{key}.list"))
        .w_full()
        .pl(12.0)
        .pr(8.0)
        .pb(10.0)
        .gap(2.0)
        .children(entries.map(|at| entry(tokens, pane, key, setting, at)))
        .child(foot)
}
