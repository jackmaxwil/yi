//! The settings of the chosen group, one per row, and what was found of a search.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Cursor, El, GrowthSpec, ScrollSpec, TextStyle, col, el, row, text};
use yd_core::command::table::{Route, Run};
use yd_core::ids::{PaneId, SettingKey};
use yd_core::msg::Msg;
use yd_core::reduce::state::LocalEngine;
use yd_core::reduce::step::commands::LOCAL_RUN;
use yd_core::settings::schema::{Control, Setting};
use yd_core::tokens::Tokens;
use yd_ui::kit::bars::header;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::theme::look::{BODY, CODE, LABEL, META, colour};
use yd_ui::theme::scale::{HIT, LINE_DIVIDER, SEMIBOLD, touch};
use yd_ui::win::{Win, dispatch, field};

use super::act;
use super::controls::{self, Drawn};
use super::list;
use super::state::Part;

pub const ROW: f32 = 36.0;

/// What every row is drawn from.
pub struct Look {
    pub pane: PaneId,
    pub key: String,
    pub tokens: Tokens,
    pub editing: Option<SettingKey>,
    /// The local engines as Yi last reported them, drawn on their own rows.
    pub engines: Vec<LocalEngine>,
    /// The rows of a pane one column wide.
    pub phone: bool,
    /// The press that resets what is listed was made once and waits for its second.
    pub sure: bool,
    /// The shown thread's models, `(id, name)`.
    pub models: std::rc::Rc<[(String, String)]>,
}

/// Asks Yi to run one engine verb; its answer redraws every engine row.
pub fn local(win: &mut Win, args: String) {
    let run = Run {
        text: Some(args),
        ..Run::new(LOCAL_RUN)
    };
    dispatch(win, Msg::Command(Route::Wire, run));
}

/// An engine's state and model, then the buttons that install, start or stop, and remove it.
fn engine_control(look: &Look, engine: &'static str, key: SettingKey) -> El {
    let tokens = &look.tokens;
    let found = look.engines.iter().find(|e| e.engine == engine);
    let state = found.map_or("checking…", |e| e.state.as_str());
    let said = match found.and_then(|e| e.model.as_deref()) {
        Some(model) => format!("{state} · {model}"),
        None => state.to_owned(),
    };
    let running = matches!(state, "serving" | "starting");
    let installed = !matches!(state, "not installed" | "unsupported" | "checking…");
    let button = |label: &str, verb: &'static str| {
        chip(tokens, Chip::Plain, label, None, false)
            .key(format!("{}.local.{engine}.{verb}", look.key))
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win| local(win, format!("{verb} {engine}")))
    };
    let toggle = match (installed, running) {
        (false, _) => button("Install", "install"),
        (true, false) => button("Start", "start"),
        (true, true) => button("Stop", "stop"),
    };
    let (pane, model) = (
        look.pane,
        found.and_then(|e| e.model.clone()).unwrap_or_default(),
    );
    let edit = chip(tokens, Chip::Plain, "Model", None, false)
        .key(format!("{}.local.{engine}.model", look.key))
        .cursor(Cursor::Pointer)
        .on_press(move |win: &mut Win| {
            act::open(win, pane, &key, model.clone());
        });
    row()
        .gap(6.0)
        .center_y()
        .child(
            text(said)
                .font(META.family(CODE))
                .color(colour(tokens.dim))
                .truncate(),
        )
        .child(toggle)
        .child(edit)
        .children(installed.then(|| button("Remove", "remove")))
}

/// The width a row keeps for its setting's name, beside a value that would take it all.
const NAMED: f32 = 96.0;

fn setting_row(look: &Look, win: &Win, setting: &Setting, first: bool) -> El {
    let (tokens, pane) = (&look.tokens, look.pane);
    let skey = setting.key.as_str();
    let editing = look.editing.as_ref() == Some(&setting.key);
    // A scene has no field of its own to type into, and draws an empty one.
    let field = editing.then(|| {
        let own = win.edits.get(&field(pane, Part::Row.name()));
        own.cloned().unwrap_or_default()
    });
    let field = field.as_ref();
    let named = format!("{}.control.{skey}", look.key);
    let control = match yd_core::local_engine_of(skey).filter(|_| !editing) {
        Some(engine) => engine_control(look, engine, setting.key.clone()),
        None => controls::control(
            &Drawn {
                pane,
                key: &named,
                tokens,
                field,
                models: &look.models,
            },
            setting,
        ),
    };
    let name = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let reset = (setting.changed() && !look.phone).then(|| {
        let key = setting.key.clone();
        row()
            .key(format!("{}.undo.{skey}", look.key))
            .cursor(Cursor::Pointer)
            .child(text("Reset").font(LABEL).color(colour(tokens.accent)))
            .on_press(move |win: &mut Win| act::reset(win, pane, vec![key.clone()]))
    });
    let short = (touch(tokens) && setting.key.as_str() == "console.sound").then_some(OPEN_ONLY);
    // Invariant: a control with a long value gives up width before the setting's name does.
    let lines = col()
        .grow(1.0)
        .min_w(NAMED)
        .gap(2.0)
        .child(fit(
            text(setting.name.to_string())
                .font(name)
                .color(colour(tokens.fg)),
            look.phone,
        ))
        .children(short.map(|short| {
            let short = text(short).font(LABEL).color(colour(tokens.dim));
            short.key(format!("{named}.short")).wrap()
        }));
    let high = HIT.of(tokens).max(ROW);
    // A phone marks a changed row with a small accent dot: the Mac's bar read as a loud stripe.
    let mark = setting.changed().then(|| match look.phone {
        true => el()
            .key(format!("{}.changed.{skey}", look.key))
            .absolute(3.0, high / 2.0 - 3.0)
            .size(5.0, 5.0)
            .radius(2.5)
            .fill(colour(tokens.accent)),
        false => el()
            .absolute(4.0, 9.0)
            .size(2.0, high - 18.0)
            .radius(1.0)
            .fill(colour(tokens.need)),
    });
    let line = row().key(format!("{}.row.{skey}", look.key)).w_full();
    let line = match look.phone {
        true => line.min_h(high).py(6.0),
        false => line.h(high),
    };
    // A finger has nothing to rest on a row: what a setting does is told on a Mac.
    let line = match touch(tokens) || setting.description.is_empty() {
        true => line,
        false => line.help(setting.description.to_string()),
    };
    let opens = matches!(setting.control, Control::List | Control::Json);
    let open = field.filter(|_| opens);
    // A finger opens it anywhere on its line: the value alone is too low to press.
    let line = match opens && touch(tokens) {
        true => {
            let (setting, open) = (setting.clone(), open.is_some());
            line.cursor(Cursor::Pointer)
                .on_press(move |win: &mut Win| act::turn(win, pane, &setting, open))
        }
        false => line,
    };
    let line = match open {
        Some(_) => line.key(format!("{}.line.{skey}", look.key)),
        None => line,
    };
    let line = line
        .pl(12.0)
        .pr(8.0)
        .gap(16.0)
        .center_y()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            colour(LINE_DIVIDER.of(tokens)),
        )
        .children(mark)
        .child(lines)
        .children(reset)
        .child(control);
    let Some(edit) = open else {
        return line;
    };
    let editor = list::editor(tokens, pane, &named, setting, edit);
    col()
        .key(format!("{}.row.{skey}", look.key))
        .w_full()
        .child(line)
        .child(editor)
}

/// What the chime does not do on a phone: the app is suspended soon after it leaves the screen, and
/// no gateway for pushes is named yet.
const OPEN_ONLY: &str = "Only while Yi is open";

/// A phone's name wraps to two lines before it is cut; a Mac's takes one.
fn fit(words: El, phone: bool) -> El {
    match phone {
        true => words.max_lines(2),
        false => words.truncate(),
    }
}

/// A number that moves when a kept row must be drawn again: what it shows, and how.
fn stamp(look: &Look, rows: &[Setting]) -> u64 {
    let mut hasher = DefaultHasher::new();
    (
        format!("{rows:?}"),
        format!("{:?}", look.tokens),
        (&look.editing, look.phone, look.sure),
        format!("{:?}", look.engines),
    )
        .hash(&mut hasher);
    hasher.finish()
}

/// "Reset", which takes `keys` back to their defaults once it is sure.
fn reset_row(look: &Look, keys: &[SettingKey]) -> El {
    let (pane, keys) = (look.pane, keys.to_vec());
    let (words, face) = match look.sure {
        true => (format!("Reset {}?", keys.len()), Chip::Pill),
        false => ("Reset".to_owned(), Chip::Plain),
    };
    let reset = chip(&look.tokens, face, &words, None, false)
        .key(format!("{}.reset", look.key))
        .h(HIT.of(&look.tokens).max(19.0))
        .on_press(move |win: &mut Win| act::reset_these(win, pane, keys.clone()));
    header(&look.tokens, Vec::new(), vec![reset]).key(format!("{}.pane-header", look.key))
}

/// The rows of a scroll viewport, and the reset of `under` after the last; only those in view are
/// built.
fn list(look: Look, rows: Vec<Setting>, under: Vec<SettingKey>) -> El {
    let version = stamp(&look, &rows);
    let key = look.key.clone();
    let count = rows.len().saturating_add(usize::from(!under.is_empty()));
    let high = HIT.of(&look.tokens).max(ROW);
    let frame = Rc::new((look, rows));
    let named = Rc::clone(&frame);
    let stack = col()
        .key(format!("{key}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            high,
            move |_: &Win, at| {
                let key = &named.0.key;
                Cow::Owned(match named.1.get(at) {
                    Some(setting) => format!("{key}.row.{}", setting.key.as_str()),
                    None => format!("{key}.pane-header"),
                })
            },
            move |win: &Win, at| match frame.1.get(at) {
                Some(setting) => setting_row(&frame.0, win, setting, at == 0),
                None => reset_row(&frame.0, &under),
            },
        )
        .virtual_rows_version(version);
    col()
        .key(format!("{key}.rows"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack)
}

/// What the column says when nothing is listed or something went wrong.
fn sentence(look: &Look, words: String, bad: bool) -> El {
    let ink = if bad {
        look.tokens.bad
    } else {
        look.tokens.faint
    };
    col()
        .key(format!("{}.notice", look.key))
        .w_full()
        .min_h(look.tokens.row)
        .px(look.tokens.gutter)
        .center_y()
        .child(
            text(words)
                .font(META)
                .color(colour(ink))
                .wrap_anywhere()
                .min_w(0.0),
        )
}

/// What puts the listed defaults back, the pages a search found, the rows and, under them,
/// whatever has to be said.
pub fn view(look: Look, shown: Vec<Setting>, pages: Vec<El>, said: Option<(String, bool)>) -> El {
    let keys: Vec<SettingKey> = shown
        .iter()
        .filter(|s| s.changed())
        .map(|s| s.key.clone())
        .collect();
    // In one column it ends the list, where a bar over it would push every row down.
    let (over, under) = match look.phone || keys.is_empty() {
        true => (None, keys),
        false => (Some(reset_row(&look, &keys)), Vec::new()),
    };
    let none = shown.is_empty() && pages.is_empty() && said.is_none();
    let empty = none.then(|| sentence(&look, "None".to_owned(), false));
    let said = said.map(|(words, bad)| sentence(&look, words, bad));
    col()
        .key(format!("{}.settings-column", look.key))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .children(over)
        .children(empty)
        .children(pages)
        .child(list(look, shown, under))
        .children(said)
}
