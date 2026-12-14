//! The left column: the search box, the groups with how many of their settings differ from
//! the defaults, and the footer.

use rune::{Cursor, El, KeyEvent, Tx, col, el, row, spacer, text, text_input};
use yd_core::ids::PaneId;
use yd_core::settings::schema::{Setting, Store};
use yd_core::settings::store::browse;
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs as icons;
use yd_ui::kit::bars::footer;
use yd_ui::kit::icons::{SEARCH, glyph};
use yd_ui::kit::key_hint::key_hint;
use yd_ui::theme::look::{BODY, LABEL, META, NONE, colour};
use yd_ui::theme::scale::{HIT, LINE_DIVIDER, LINE_PICKED};
use yd_ui::win::Win;

use super::act;
use super::state::{Part, State, Tab};

pub const WIDTH: f32 = 190.0;

pub struct Drawn<'a> {
    pub pane: PaneId,
    pub key: &'a str,
    pub tokens: &'a Tokens,
    pub rows: &'a [Setting],
    pub state: &'a State,
    /// The search field to draw: [`super::fields::drawn`].
    pub search: &'a rune::TextEdit,
    /// The key that shows Settings, as the map has it.
    pub hint: String,
    /// The groups are a list to pick from, a phone's: none is in front until one is picked.
    pub listing: bool,
}

pub(super) fn search_box(d: &Drawn<'_>) -> El {
    let (tokens, pane) = (d.tokens, d.pane);
    let hint = format!("Search {} settings", d.rows.len());
    let field = text_input(d.search, LABEL)
        .single_line()
        .key(format!("{}.search.input", d.key))
        .grow(1.0)
        .min_w(0.0)
        .color(colour(tokens.fg))
        .placeholder(&hint, colour(tokens.faint))
        .label(&hint)
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .on_edit(move |win: &mut Win| act::edit(win, pane, Part::Search))
        .on_input_change(move |win: &mut Win, _: &mut Tx| act::searched(win, pane))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            act::search_key(win, pane, event)
        });
    row()
        .key(format!("{}.search", d.key))
        .w_full()
        .px(3.0)
        .py(3.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(22.0)
                .px(7.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(colour(tokens.raised))
                .child(glyph(&SEARCH, 11.0, tokens.faint))
                .child(field)
                .children(key_hint(tokens, &d.hint)),
        )
}

fn group_row(d: &Drawn<'_>, name: &str, changed: usize, on: bool) -> El {
    let (tokens, pane) = (d.tokens, d.pane);
    let ink = if on { tokens.fg } else { tokens.dim };
    let named = name.to_owned();
    let count = (changed > 0).then(|| {
        text(changed.to_string())
            .font(META)
            .color(colour(tokens.faint))
    });
    row()
        .key(format!("{}.group.{name}", d.key))
        .w_full()
        .h(tokens.row)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .fill(colour(if on { tokens.selected } else { NONE }))
        .cursor(Cursor::Pointer)
        .children(on.then(|| {
            el().absolute(0.0, 0.0)
                .size(2.0, tokens.row)
                .fill(colour(LINE_PICKED.of(tokens)))
        }))
        .child(text(name).font(BODY).color(colour(ink)))
        .child(spacer())
        .children(count)
        .on_press(move |win: &mut Win| act::group(win, pane, &named))
}

/// The icon a phone's list draws beside a group, by its name.
fn icon_of(group: &str) -> &'static rune::Icon {
    match group {
        "Appearance" => &icons::DROP,
        "Layout" | "Interface" => &icons::PANEL,
        "Chat" => &icons::CHAT,
        "Terminal" => &icons::TERM,
        "Machines" | "Local" => &icons::MONITOR,
        "Daemons" => &icons::PLAY,
        "Plugins" => &icons::PLUS,
        "Projects" => &icons::FOLDER,
        "Models" => &icons::TARGET,
        "Permissions" => &icons::SHIELD,
        "Agents" => &icons::BRANCH,
        "Budget" => &icons::PULSE,
        _ => &icons::SLIDERS,
    }
}

/// A line of what `group` holds: the values of its first settings a person picks, not the
/// lists and paths only a file holds.
fn says(rows: &[Setting], group: &str) -> String {
    use yd_core::settings::schema::{Control, SettingValue};
    let picked = |row: &&Setting| {
        let listed = matches!(row.control, Control::Other(_) | Control::Text);
        let kept = matches!(row.effective(), None | Some(SettingValue::Json(_)));
        !listed && !kept
    };
    let set = rows
        .iter()
        .filter(|row| row.group == group)
        .filter(picked)
        .map(yd_core::settings::store::value::shown);
    set.take(2).collect::<Vec<_>>().join(" · ")
}

/// One group as a phone lists it: its icon, its name, what it holds, and the way in.
fn listed_row(d: &Drawn<'_>, name: &str, first: bool) -> El {
    let (tokens, pane) = (d.tokens, d.pane);
    let key = format!("{}.group.{name}", d.key);
    let said = says(d.rows, name);
    let named = name.to_owned();
    let tile = row()
        .key(format!("{key}.icon"))
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .fill(colour(tokens.raised))
        .child(glyph(icon_of(name), 15.0, tokens.fg));
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .justify_center()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            colour(LINE_DIVIDER.of(tokens)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text(name).font(BODY).color(colour(tokens.fg)))
                .child(spacer())
                .child(
                    text(said.clone())
                        .key(format!("{key}.says"))
                        .font(LABEL)
                        .color(colour(tokens.faint))
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(text("›").font(BODY).color(colour(tokens.faint))),
        );
    let label = match said.is_empty() {
        true => name.to_owned(),
        false => format!("{name}, {said}"),
    };
    row()
        .key(key)
        .role("button")
        .label(label)
        .w_full()
        .h(HIT.of(tokens))
        .pl(10.0)
        .pr(10.0)
        .gap(10.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(tile)
        .child(words)
        .on_press(move |win: &mut Win| act::group(win, pane, &named))
}

/// The groups as a phone lists them, the app's own and then Yi's, each set on a card.
fn listed(d: &Drawn<'_>) -> Vec<El> {
    let tokens = d.tokens;
    let groups = browse::groups(d.rows);
    let store = |name: &str| {
        let first = d.rows.iter().find(|row| row.group == name);
        first.map(|row| row.store)
    };
    [(Store::App, "This app"), (Store::Yi, "Yi")]
        .into_iter()
        .filter_map(|(kept, heading)| {
            let names: Vec<&str> = groups
                .iter()
                .map(|group| group.name.as_str())
                .filter(|name| store(name).as_ref() == Some(&kept))
                .collect();
            (!names.is_empty()).then(|| {
                let rows = names
                    .iter()
                    .enumerate()
                    .map(|(n, name)| listed_row(d, name, n == 0));
                col()
                    .w_full()
                    .gap(6.0)
                    .pt(14.0)
                    .child(
                        text(heading)
                            .font(LABEL)
                            .color(colour(tokens.faint))
                            .pl(12.0),
                    )
                    .child(
                        col()
                            .w_full()
                            .radius(10.0)
                            .fill(colour(tokens.raised))
                            .children(rows),
                    )
            })
        })
        .collect()
}

pub fn view(d: &Drawn<'_>) -> El {
    let tokens = d.tokens;
    let front = (d.state.tab == Tab::Group && d.state.search.trim().is_empty())
        .then(|| d.state.group_in(d.rows).filter(|_| !d.listing))
        .flatten();
    let groups = browse::groups(d.rows);
    let list = col()
        .key(format!("{}.groups", d.key))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(3.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .children(match d.listing {
            true => listed(d),
            false => groups
                .iter()
                .map(|group| {
                    let on = front.as_deref() == Some(group.name.as_str());
                    group_row(d, &group.name, group.changed, on)
                })
                .collect(),
        });
    let pane = d.pane;
    let changed = browse::changed(d.rows);
    let only = text("Show only changed")
        .font(LABEL)
        .color(colour(tokens.dim));
    let bar = footer(
        tokens,
        vec![
            text(format!("{changed} changed"))
                .font(LABEL)
                .color(colour(tokens.faint)),
        ],
        vec![
            row()
                .key(format!("{}.only-changed", d.key))
                .cursor(Cursor::Pointer)
                .child(only)
                .on_press(move |win: &mut Win| act::tab(win, pane, Tab::Changed.id())),
        ],
    )
    .key(format!("{}.footer", d.key));
    col()
        .key(format!("{}.groups-column", d.key))
        .w(WIDTH)
        .h_full()
        .min_h(0.0)
        .child(search_box(d))
        .child(list)
        .child(bar)
}
