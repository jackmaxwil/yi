//! The control at the right of a setting row: a toggle, a select, a segmented choice, a
//! slider, a colour or a field to type into.

use rune::{
    Autocapitalize, Cursor, El, Key, KeyEvent, PopupItem, PopupMenu, TextEdit, Tx, el, row, text,
    text_input,
};
use yd_core::command::table::Run;
use yd_core::ids::{PaneId, SettingKey};
use yd_core::pane::PaneKind;
use yd_core::settings::schema::{Choice, Control, Setting, SettingValue};
use yd_core::settings::store::value::{listed, reading, shown, table};
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::a11y;
use yd_ui::grid_view::picker;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::kit::segmented::segmented;
use yd_ui::kit::select::select;
use yd_ui::kit::slider::slider;
use yd_ui::kit::toggle::toggle;
use yd_ui::menu::command_box;
use yd_ui::theme::look::{CODE, LABEL, NONE, colour};
use yd_ui::theme::scale::{HIT, LINE_SWATCH, touch};
use yd_ui::win::Win;

use super::act;
use super::state::Part;

/// What a row's control is drawn from.
pub struct Drawn<'a> {
    pub pane: PaneId,
    pub key: &'a str,
    pub tokens: &'a Tokens,
    /// The row's own field, while this row is the one being typed into.
    pub field: Option<&'a TextEdit>,
    /// The shown thread's models, `(id, name)`, so a model reads by its name.
    pub models: &'a [(String, String)],
}

/// A list of names as a row has room for: two, then how many more.
fn few(names: Vec<String>) -> String {
    match names.as_slice() {
        [] => "none".to_owned(),
        [one] => one.clone(),
        [one, two] => format!("{one}, {two}"),
        [one, two, rest @ ..] => format!("{one}, {two}, +{}", rest.len()),
    }
}

/// The shown session's name for the model `setting` holds, shortened as the chat names it.
pub(super) fn model_name(setting: &Setting, models: &[(String, String)]) -> Option<String> {
    let Some(SettingValue::Text(id)) = setting.effective() else {
        return None;
    };
    let (_, name) = models.iter().find(|(value, _)| value == id)?;
    Some(crate::chat::messages::short(name).to_owned())
}

/// The value as a person reads it: a model by its name, folders by their last part, a
/// count by what it counts. Ids, paths and raw lists are a file's words.
fn said(setting: &Setting, models: &[(String, String)]) -> String {
    use yd_core::settings::store::{FOLDED, PROJECTS};
    let last = |path: &str| crate::thread_list::project(path).to_owned();
    if let Some(name) = model_name(setting, models) {
        return name;
    }
    let names = || listed(setting).unwrap_or_default().into_iter();
    match (setting.key.as_str(), setting.effective()) {
        (_, Some(SettingValue::Text(id))) if setting.control == Control::Model => last(id),
        (PROJECTS | FOLDED, Some(SettingValue::Json(_))) => {
            // A Yi checkout's folder is a number under its lanes, which names nothing.
            let read = |name: String| match name.chars().all(|c| c.is_ascii_digit()) {
                true => format!("checkout {name}"),
                false => name,
            };
            few(names().map(|name| read(last(&name))).collect())
        }
        ("models.recent", Some(SettingValue::Number(n))) => format!("{n} models"),
        _ if setting.control == Control::List => few(names().collect()),
        _ if setting.control == Control::Json => few(table(setting)),
        _ => shown(setting),
    }
}

fn flag(setting: &Setting) -> bool {
    matches!(setting.effective(), Some(SettingValue::Flag(true)))
}

fn text_of(setting: &Setting) -> String {
    match setting.effective() {
        Some(SettingValue::Text(text)) => text.to_string(),
        _ => String::new(),
    }
}

fn number_of(setting: &Setting) -> f64 {
    match setting.effective() {
        Some(SettingValue::Number(n)) => *n,
        _ => 0.0,
    }
}

fn pick(choices: &[Choice]) -> Vec<(String, String)> {
    choices
        .iter()
        .map(|c| (c.value.to_string(), c.label.to_string()))
        .collect()
}

/// A select over `choices`: its menu is a native pop-up under the control.
fn menu(d: &Drawn<'_>, setting: &Setting, choices: &[Choice]) -> El {
    let (pane, anchor, key) = (d.pane, d.key.to_owned(), setting.key.clone());
    let (items, now) = (pick(choices), text_of(setting));
    select(d.tokens, &shown(setting))
        .key(anchor.clone())
        .on_press(move |_: &mut Win, tx: &mut Tx| {
            let menu = PopupMenu::new().items(
                items
                    .iter()
                    .map(|(value, label)| PopupItem::new(value, label).checked(*value == now)),
            );
            let key = key.clone();
            tx.popup_menu(
                menu,
                anchor.as_str(),
                move |win: &mut Win, picked: Option<&str>, _: &mut Tx| {
                    if let Some(value) = picked {
                        act::set(
                            win,
                            pane,
                            &key,
                            Some(SettingValue::Text(value.to_owned().into())),
                        );
                    }
                },
            );
        })
}

fn segments(d: &Drawn<'_>, setting: &Setting, choices: &[Choice]) -> El {
    let (pane, key) = (d.pane, setting.key.clone());
    let items = pick(choices);
    let labels: Vec<&str> = items.iter().map(|(_, label)| label.as_str()).collect();
    let at = items
        .iter()
        .position(|(value, _)| *value == text_of(setting))
        .unwrap_or(usize::MAX);
    segmented(d.tokens, d.key, &labels, at, {
        let items = items.clone();
        move |win: &mut Win, index: usize| {
            if let Some((value, _)) = items.get(index) {
                act::set(
                    win,
                    pane,
                    &key,
                    Some(SettingValue::Text(value.clone().into())),
                );
            }
        }
    })
}

fn slide(d: &Drawn<'_>, setting: &Setting, control: &Control) -> El {
    let Control::Slider { min, max, .. } = control else {
        return el();
    };
    let (pane, key, now) = (d.pane, setting.key.clone(), number_of(setting));
    let (min, max) = (*min, *max);
    let share = if max > min {
        (now - min) / (max - min)
    } else {
        0.0
    };
    // Hundredths: a drag sets a setting only when it crosses one, not on every pixel.
    slider(
        d.tokens,
        d.key,
        share as f32,
        &reading(control, now),
        move |win: &mut Win, to: f32| {
            let value = ((min + f64::from(to) * (max - min)) * 100.0).round() / 100.0;
            if (value - now).abs() > f64::EPSILON {
                act::set(win, pane, &key, Some(SettingValue::Number(value)));
            }
        },
    )
}

fn swatch(tokens: &Tokens, hex: &str) -> Option<El> {
    let ink: Rgba = Rgba::parse(hex)?;
    Some(
        el().size(12.0, 12.0)
            .radius(3.0)
            .fill(colour(ink))
            .border(1.0, colour(LINE_SWATCH.of(tokens)))
            .key(format!("{hex}.swatch")),
    )
}

/// The value as a chip of mono text that opens the row's own field when pressed.
fn typed(d: &Drawn<'_>, setting: &Setting, control: &Control) -> El {
    let (pane, tokens) = (d.pane, d.tokens);
    // A list and a table are edited under their row, where there is room for them.
    let below = matches!(control, Control::List | Control::Json);
    if let Some(edit) = d.field.filter(|_| !below) {
        let key = setting.key.clone();
        return text_input(edit, LABEL.family(CODE))
            .single_line()
            .key(d.key.to_owned())
            .w(150.0)
            .h(20.0)
            .px(6.0)
            .radius(5.0)
            .fill(colour(tokens.raised))
            .color(colour(tokens.fg))
            .caret(colour(tokens.accent), a11y::selection(tokens))
            .autofocus()
            .autocapitalize(Autocapitalize::None)
            .autocorrect(false)
            .on_edit(move |win: &mut Win| act::field(win, pane, Part::Row))
            .on_submit(move |win: &mut Win, _: &mut Tx| act::commit(win, pane, &key))
            .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
                let leave = event.key == Key::Escape;
                if leave {
                    act::cancel(win, pane);
                }
                leave
            });
    }
    let open = d.field.is_some();
    let words = match (open, control) {
        // Its entries are drawn under it, whole.
        (true, Control::List) => format!("{} set", listed(setting).unwrap_or_default().len()),
        _ => said(setting, d.models),
    };
    let value = text(words)
        .font(LABEL.family(CODE))
        .color(colour(tokens.dim))
        .truncate()
        .min_w(0.0);
    let swatch = matches!(control, Control::Colour)
        .then(|| swatch(tokens, &text_of(setting)))
        .flatten();
    let editable = !matches!(control, Control::Other(_));
    let chip = row()
        .shrink()
        .h(20.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(5.0)
        .fill(colour(if editable { tokens.raised } else { NONE }))
        .children(swatch)
        .child(value);
    if !editable {
        return chip.key(d.key.to_owned());
    }
    let setting = setting.clone();
    // A finger's height around the value, which stays as low as it is drawn.
    let press = match touch(tokens) {
        true => row().shrink().h(HIT.of(tokens)).center_y().child(chip),
        false => chip,
    };
    press
        .key(d.key.to_owned())
        .cursor(Cursor::Pointer)
        .on_press(move |win: &mut Win| act::turn(win, pane, &setting, open))
}

/// The control for `setting`, keyed `d.key`.
pub fn control(d: &Drawn<'_>, setting: &Setting) -> El {
    named(unnamed(d, setting), setting)
}

/// A control says which setting it sets, whatever words it shows.
fn named(control: El, setting: &Setting) -> El {
    control.label(setting.name.to_string())
}

fn unnamed(d: &Drawn<'_>, setting: &Setting) -> El {
    let (pane, key): (PaneId, SettingKey) = (d.pane, setting.key.clone());
    match &setting.control {
        Control::Toggle => {
            let on = flag(setting);
            toggle(d.tokens, d.key, on).on_press(move |win: &mut Win| {
                act::set(win, pane, &key, Some(SettingValue::Flag(!on)))
            })
        }
        Control::Select(choices) => menu(d, setting, choices),
        Control::Theme(choices) => row()
            .gap(6.0)
            .center_y()
            .child(menu(d, setting, choices))
            .child(
                chip(d.tokens, Chip::Plain, "Edit", None, false)
                    .key(format!("{}.edit", d.key))
                    .on_press(|win: &mut Win, tx: &mut Tx| {
                        if let Some(show) = picker::show(PaneKind::Themes) {
                            command_box::run(win, tx, Run::new(show));
                        }
                    }),
            ),
        Control::Segmented(choices) => segments(d, setting, choices),
        control @ Control::Slider { .. } => slide(d, setting, control),
        control => typed(d, setting, control),
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use yd_core::settings::schema::{Control, Setting, SettingValue};
    use yd_core::settings::store::{FOLDED_ROW, PROJECTS_ROW};

    use super::said;

    fn set(row: Setting, value: SettingValue) -> Setting {
        Setting {
            value: Some(value),
            ..row
        }
    }

    fn json(raw: &'static str) -> SettingValue {
        SettingValue::Json(Cow::Borrowed(raw))
    }

    /// Dies with a whole path, a lane's "30", a model's raw id or "5 set" on
    /// a row: the phone's changed settings showed each, and a row says what a person reads.
    #[test]
    fn a_rows_value_reads_as_words() {
        let models = [(
            "openrouter/deepseek/deepseek-v4.1-flash-1017".to_owned(),
            "DeepSeek V4.1 Flash 1017".to_owned(),
        )];
        let recent = r#"["/Users/ana/Development/yi","/Users/ana/legios","/w/a","/w/b","/w/c"]"#;
        let projects = set(PROJECTS_ROW, json(recent));
        assert_eq!(said(&projects, &models), "yi, legios, +3");
        let folded = set(FOLDED_ROW, json(r#"["legios","30"]"#));
        assert_eq!(said(&folded, &models), "legios, checkout 30");
        let model = Setting {
            control: Control::Model,
            ..set(
                FOLDED_ROW,
                SettingValue::Text(Cow::Borrowed(
                    "openrouter/deepseek/deepseek-v4.1-flash-1017",
                )),
            )
        };
        assert_eq!(said(&model, &models), "DeepSeek V4.1 Flash");
        assert_eq!(said(&model, &[]), "deepseek-v4.1-flash-1017");
        let recent_models = Setting {
            key: yd_core::ids::SettingKey::fixed("models.recent"),
            control: Control::Other(Cow::Borrowed("list")),
            ..set(FOLDED_ROW, SettingValue::Number(5.0))
        };
        assert_eq!(said(&recent_models, &models), "5 models");
    }
}
