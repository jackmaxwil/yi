//! The left column: the search box, and the one list of what there is to open: the groups with
//! how many of their settings differ from the defaults, and the pages that are no group.

use rune::{Cursor, El, Icon, KeyEvent, Tx, col, el, row, spacer, text, text_input};
use yd_core::ids::PaneId;
use yd_core::settings::schema::{Control, Setting};
use yd_core::settings::store::browse;
use yd_core::settings::store::value::shown;
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs as icons;
use yd_ui::kit::icons::{LOWER, SEARCH, glyph};
use yd_ui::kit::key_hint::key_hint;
use yd_ui::line_icon;
use yd_ui::theme::look::{BODY, LABEL, META, NONE, colour};
use yd_ui::theme::scale::{HIT, LINE_PICKED, soft_edges};
use yd_ui::win::Win;

use super::act;
use super::state::{Part, State, Tab};

static LOCK: Icon = line_icon!(
    "lock",
    r#"<path d="M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3"/>"#
);
pub const WIDTH: f32 = 190.0;
/// Room beside a phone's cards and its search field: 16 points on the glass under its zoom.
pub(super) const MARGIN: f32 = 12.0;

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
    /// The shown session's models, by id and the name the server gives each.
    pub models: &'a [(String, String)],
}

pub(super) fn search_box(d: &Drawn<'_>) -> El {
    let (tokens, pane) = (d.tokens, d.pane);
    let field = text_input(d.search, LABEL)
        .single_line()
        .key(format!("{}.search.input", d.key))
        .grow(1.0)
        .min_w(0.0)
        .color(colour(tokens.fg))
        .placeholder("Search", colour(tokens.faint))
        .label("Search")
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .on_edit(move |win: &mut Win| act::edit(win, pane, Part::Search))
        .on_input_change(move |win: &mut Win, _: &mut Tx| act::searched(win, pane))
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            act::search_key(win, pane, event)
        });
    row()
        .key(format!("{}.search", d.key))
        .w_full()
        .px(if d.listing { MARGIN } else { 3.0 })
        .py(3.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(HIT.of(tokens).max(22.0))
                .px(if d.listing { 10.0 } else { 7.0 })
                .gap(6.0)
                .center_y()
                .radius(if d.listing { HIT.of(tokens) / 2.0 } else { 6.0 })
                .fill(colour(tokens.raised))
                .child(glyph(&SEARCH, 11.0, tokens.faint))
                .child(field)
                .children(key_hint(tokens, &d.hint)),
        )
}

fn side_row(d: &Drawn<'_>, key: String, name: &str, changed: usize, on: bool) -> El {
    let tokens = d.tokens;
    let ink = if on { tokens.fg } else { tokens.dim };
    let count = (changed > 0).then(|| {
        text(changed.to_string())
            .font(META)
            .color(colour(tokens.faint))
    });
    row()
        .key(format!("{}.{key}", d.key))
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
}

/// One of the pages that are no group, as the wide pane's list has it.
fn page_row(d: &Drawn<'_>, tab: Tab, changed: usize) -> El {
    let (pane, on) = (
        d.pane,
        d.state.tab == tab && d.state.search.trim().is_empty(),
    );
    let key = format!("way.{}", tab as u32);
    side_row(d, key, tab.title(), changed, on)
        .on_press(move |win: &mut Win| act::tab(win, pane, tab))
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
        "Plugins" | "Extensions" => &icons::PLUS,
        "MCP" => &icons::GLOBE,
        "Providers" => &icons::TARGET,
        "Projects" => &icons::FOLDER,
        "Update" => &LOWER,
        "Models" => &icons::TARGET,
        "Permissions" => &icons::SHIELD,
        "Security" => &LOCK,
        "Agents" => &icons::BRANCH,
        "Budget" => &icons::PULSE,
        _ => &icons::SLIDERS,
    }
}

/// What `group` has picked, where the name says what was: the theme in use, or its first model.
/// Any other value ("Off", "2 of 3 on") says nothing without the row it belongs to.
pub(super) fn says(rows: &[Setting], group: &str, models: &[(String, String)]) -> String {
    let rows = rows.iter().filter(|row| row.group == group);
    let mut named = rows.filter_map(|row| match row.control {
        Control::Theme(_) => row.effective().map(|_| shown(row)),
        _ => super::controls::model_name(row, models),
    });
    named.next().unwrap_or_default()
}

/// One group as a phone lists it.
fn listed_row(d: &Drawn<'_>, name: &str, first: bool) -> El {
    let (pane, named) = (d.pane, name.to_owned());
    let key = format!("{}.group.{name}", d.key);
    let said = says(d.rows, name, d.models);
    way(d.tokens, key, name, said, first)
        .on_press(move |win: &mut Win| act::group(win, pane, &named))
}

/// The pages that are no group of settings: a phone lists them as a card of their own.
const WAYS: [Tab; 4] = [Tab::Plugins, Tab::Mcp, Tab::Providers, Tab::Update];

/// Whether `words` name the page `tab`, by its title or by what is done on it.
fn names(tab: Tab, words: &str) -> bool {
    let also = match tab {
        Tab::Plugins => "yi plugins install",
        Tab::Mcp => "servers tools log in",
        Tab::Providers => "model api key log in models",
        Tab::Update => "yi version release upgrade",
        Tab::Group | Tab::All | Tab::Changed => "",
    };
    let text = format!("{} {also}", tab.title()).to_lowercase();
    words
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// The pages a search finds beside the settings, which the wide pane always lists.
pub(super) fn pages(d: &Drawn<'_>, words: &str) -> Vec<El> {
    let found = WAYS.into_iter().filter(|tab| names(*tab, words));
    let rows = found.enumerate();
    rows.map(|(n, tab)| tab_row(d, tab, n == 0)).collect()
}

/// What is open, and the way back from it to the list of groups, where no top row has them.
pub(super) fn back(d: &Drawn<'_>) -> El {
    let name = d.state.open().unwrap_or_default();
    let (tokens, pane) = (d.tokens, d.pane);
    row()
        .key(format!("{}.back", d.key))
        .role("button")
        .label("All settings")
        .h(HIT.of(tokens).max(24.0))
        .px(tokens.gutter)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(
            text(format!("‹ {name}"))
                .font(BODY)
                .color(colour(tokens.fg)),
        )
        .on_press(move |win: &mut Win| act::groups(win, pane))
}

fn tab_row(d: &Drawn<'_>, tab: Tab, first: bool) -> El {
    let (pane, name) = (d.pane, tab.title());
    let key = format!("{}.way.{}", d.key, tab as u32);
    way(d.tokens, key, name, String::new(), first)
        .on_press(move |win: &mut Win| act::tab(win, pane, tab))
}

/// A way in on a phone's list: its icon, its name, what it holds, and a chevron.
fn way(tokens: &Tokens, key: String, name: &str, said: String, first: bool) -> El {
    let tile = row()
        .key(format!("{key}.icon"))
        .size(26.0, 26.0)
        .center()
        .child(glyph(icon_of(name), 16.0, tokens.dim));
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .justify_center()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            colour(tokens.fg.alpha(0.06)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text(name).font(BODY).color(colour(tokens.fg)))
                .child(spacer())
                .children((!said.is_empty()).then(|| {
                    text(said.clone())
                        .key(format!("{key}.says"))
                        .font(LABEL)
                        .color(colour(tokens.faint))
                        .truncate()
                        .shrink()
                        .min_w(0.0)
                }))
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
        .px(12.0)
        .gap(10.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(tile)
        .child(words)
}

/// A phone's cards, each of a few groups that go together; a group named in none is in the last.
const CARDS: [&[&str]; 4] = [
    &["Appearance", "Layout", "Motion", "Interface"],
    &["Chat", "Projects", "Terminal"],
    &["Models", "Local", "Agents", "Budget"],
    &["Permissions", "Security", "Tools"],
];

/// The groups as a phone lists them, set on small cards with no heading: a name says enough.
fn listed(d: &Drawn<'_>) -> Vec<El> {
    let tokens = d.tokens;
    let groups = browse::groups(d.rows);
    let has = |name: &&str| groups.iter().any(|group| group.name == *name);
    let known = |name: &&str| CARDS.iter().any(|card| card.contains(name));
    let names = groups.iter().map(|group| group.name.as_str());
    let rest: Vec<&str> = names.filter(|name| !known(name)).collect();
    let cards = CARDS
        .iter()
        .map(|card| card.iter().copied().filter(has).collect());
    let cards = cards
        .chain([rest])
        .filter(|card: &Vec<&str>| !card.is_empty());
    let mut cards: Vec<Vec<El>> = cards
        .map(|names| {
            let rows = names.iter().enumerate();
            rows.map(|(n, name)| listed_row(d, name, n == 0)).collect()
        })
        .collect();
    let ways = WAYS.iter().enumerate();
    cards.push(ways.map(|(n, tab)| tab_row(d, *tab, n == 0)).collect());
    let drawn = cards.into_iter().enumerate().map(|(at, rows)| {
        // A quiet step above the window, as an iPhone's grouped list is.
        col()
            .key(format!("{}.cards.{at}", d.key))
            .w_full()
            .mt(14.0)
            .radius(14.0)
            .fill(colour(tokens.fg.alpha(0.05)))
            .children(rows)
    });
    drawn.collect()
}

pub fn view(d: &Drawn<'_>) -> El {
    let tokens = d.tokens;
    let front = (d.state.tab == Tab::Group && d.state.search.trim().is_empty())
        .then(|| d.state.group_in(d.rows).filter(|_| !d.listing))
        .flatten();
    let (pane, changed) = (d.pane, browse::changed(d.rows));
    let list = col()
        .key(format!("{}.groups", d.key))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(if d.listing { MARGIN } else { 3.0 })
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .children(match d.listing {
            true => listed(d),
            false => {
                let groups = browse::groups(d.rows).into_iter().map(|group| {
                    let on = front.as_deref() == Some(group.name.as_str());
                    let key = format!("group.{}", group.name);
                    side_row(d, key, &group.name, group.changed, on)
                        .on_press(move |win: &mut Win| act::group(win, pane, &group.name))
                });
                let pages = WAYS.into_iter().map(|tab| page_row(d, tab, 0));
                [page_row(d, Tab::All, 0)]
                    .into_iter()
                    .chain(groups)
                    .chain(pages)
                    .chain((changed > 0).then(|| page_row(d, Tab::Changed, changed)))
                    .collect()
            }
        });
    // A phone's list ends on the way to what changed.
    if d.listing {
        let only = (changed > 0).then(|| {
            row()
                .key(format!("{}.only-changed", d.key))
                .role("button")
                .w_full()
                .h(HIT.of(tokens))
                .px(12.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .child(text("Changed").font(LABEL).color(colour(tokens.accent)))
                .on_press(move |win: &mut Win| act::tab(win, pane, Tab::Changed))
        });
        return col()
            .key(format!("{}.groups-column", d.key))
            .w(WIDTH)
            .h_full()
            .min_h(0.0)
            .child(search_box(d))
            .child(soft_edges(tokens, list.children(only).pb(12.0)));
    }
    col()
        .key(format!("{}.groups-column", d.key))
        .w(WIDTH)
        .h_full()
        .min_h(0.0)
        .child(search_box(d))
        .child(list)
}
