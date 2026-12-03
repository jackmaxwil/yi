//! The Models tab: model roles drawn as cards grouped by job, each with a sentence saying what
//! it does, where every other tab is a table. `model` and `models.primary` are one card.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use yi_tui::colors::Theme;
use yi_types::settings::{OFF_WHEN_UNSET, SettingRow};

use super::{Control, Edit, Settings, Target, clip, control, search, shown, shown_value};

pub(super) const TAB: &str = "Models";
const MAIN: &str = "model";
const PRIMARY: &str = "models.primary";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Chat,
    Helpers,
    Search,
    Advanced,
}

impl Group {
    fn heading(self) -> (&'static str, &'static str) {
        match self {
            Self::Chat => ("CHAT", "what you talk to"),
            Self::Helpers => (
                "HELPERS",
                "small side jobs · each stays off until you pick a model",
            ),
            Self::Search => ("SEARCH", ""),
            Self::Advanced => ("ADVANCED", ""),
        }
    }
}

enum Unset {
    Off,
    Default(&'static str),
}

struct Card {
    id: &'static str,
    group: Group,
    title: &'static str,
    why: &'static str,
    unset: Unset,
}

const CARDS: [Card; 8] = [
    Card {
        id: MAIN,
        group: Group::Chat,
        title: "Main model",
        why: "The model every new session starts on. Pick one and you are set.",
        unset: Unset::Off,
    },
    Card {
        id: "thinking",
        group: Group::Chat,
        title: "Thinking",
        why: "How hard it reasons before it answers. Higher is slower and costs more.",
        unset: Unset::Default("medium"),
    },
    Card {
        id: "models.suggester",
        group: Group::Helpers,
        title: "Suggester",
        why: "Writes your next prompt for you when you pause after a turn.",
        unset: Unset::Off,
    },
    Card {
        id: "models.rewriter",
        group: Group::Helpers,
        title: "Rewriter",
        why: "Adds an improve button to the composer that restates your draft before you send it.",
        unset: Unset::Off,
    },
    Card {
        id: "models.selector",
        group: Group::Helpers,
        title: "Selector",
        why: "When a command prints too much, picks the lines that explain it instead of cutting blindly.",
        unset: Unset::Off,
    },
    Card {
        id: "models.advisor",
        group: Group::Helpers,
        title: "Advisor",
        why: "A second model that reviews the work and speaks up when it sees a problem.",
        unset: Unset::Off,
    },
    Card {
        id: "models.summarizer",
        group: Group::Helpers,
        title: "Summarizer",
        why: "Shrinks long sessions and names them. Cheap and fast is fine here.",
        unset: Unset::Default("same as Main model"),
    },
    Card {
        id: "models.webSearch",
        group: Group::Search,
        title: "Web search model",
        why: "The model behind web search. Leave it unless search answers are poor.",
        unset: Unset::Default("deepseek/deepseek-v4-flash"),
    },
];

fn card_of(id: &str) -> Option<&'static Card> {
    CARDS.iter().find(|card| card.id == id)
}

fn group_of(row: &SettingRow) -> Group {
    card_of(&row.id).map_or(Group::Advanced, |card| card.group)
}

fn title_of(row: &SettingRow) -> &str {
    card_of(&row.id).map_or(row.label.as_str(), |card| card.title)
}

fn why_of(row: &SettingRow) -> &str {
    card_of(&row.id).map_or(row.help.as_str(), |card| card.why)
}

/// The rows the tab lists, in card order: the cards, then the advanced rows once shown.
/// `models.primary` has no row of its own; the Main model card carries it.
pub(super) fn rows(settings: &Settings) -> Vec<&SettingRow> {
    let Some(all) = settings.rows.as_ref() else {
        return Vec::new();
    };
    let mut out: Vec<&SettingRow> = CARDS
        .iter()
        .filter_map(|card| all.iter().find(|row| row.id == card.id))
        .collect();
    if settings.advanced {
        out.extend(
            all.iter()
                .filter(|row| row.tab == TAB && row.id != PRIMARY && card_of(&row.id).is_none()),
        );
    }
    out
}

pub(super) fn first_advanced() -> usize {
    CARDS.len()
}

pub(super) fn active(settings: &Settings) -> bool {
    super::tab_name(settings.tab) == TAB && settings.rows.is_some() && settings.wizard.is_none()
}

fn effective<'a>(settings: &'a Settings, row: &'a SettingRow) -> &'a Value {
    if row.id != MAIN {
        return &row.value;
    }
    settings
        .rows
        .iter()
        .flatten()
        .find(|other| other.id == PRIMARY && !other.value.is_null())
        .map_or(&row.value, |primary| &primary.value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Set,
    Off,
    Default,
}

fn state_of(settings: &Settings, row: &SettingRow) -> (String, State) {
    let value = effective(settings, row);
    if !value.is_null() {
        let text = if row.id == MAIN {
            shown_value(value)
        } else {
            shown(row)
        };
        return (text, State::Set);
    }
    match card_of(&row.id).map(|card| &card.unset) {
        Some(Unset::Off) => ("Pick a model".to_owned(), State::Off),
        Some(Unset::Default(text)) => ((*text).to_owned(), State::Default),
        None => (shown(row), State::Default),
    }
}

enum Block {
    Head,
    Rule(Group),
    Card(usize),
    Toggle,
}

fn why_lines(why: &str, width: usize) -> Vec<Line<'static>> {
    yi_tui::wrap::wrap_line(&Line::raw(why), width.saturating_sub(5).max(1), "")
        .into_iter()
        .take(3)
        .collect()
}

fn blocks(rows: &[&SettingRow], width: usize) -> Vec<(Block, usize)> {
    let mut out = vec![(Block::Head, 3)];
    let mut last = None;
    let mut toggled = false;
    for (index, row) in rows.iter().enumerate() {
        let group = group_of(row);
        if group == Group::Advanced {
            if !toggled {
                out.push((Block::Toggle, 2));
                toggled = true;
            }
        } else if last != Some(group) {
            out.push((Block::Rule(group), 2));
        }
        last = Some(group);
        let height = 3_usize.saturating_add(why_lines(why_of(row), width).len());
        out.push((Block::Card(index), height));
    }
    if !toggled {
        out.push((Block::Toggle, 2));
    }
    out
}

struct Plan {
    blocks: Vec<(Block, usize)>,
    total: usize,
    offset: usize,
    room: usize,
    cut: bool,
}

const CHROME: usize = 4;

fn plan(settings: &Settings, rows: &[&SettingRow], width: usize, visible: usize) -> Plan {
    let blocks = blocks(rows, width);
    let total: usize = blocks.iter().map(|(_, height)| height).sum();
    let full = visible.saturating_sub(CHROME).max(4);
    let cut = total > full;
    let room = if cut { full.saturating_sub(1) } else { full };
    let mut at = 0_usize;
    let mut span = (0, 0);
    for (block, height) in &blocks {
        if matches!(block, Block::Card(index) if *index == settings.cursor) {
            span = (at, at.saturating_add(*height));
        }
        at = at.saturating_add(*height);
    }
    let offset = span.1.saturating_sub(room).min(span.0);
    Plan {
        blocks,
        total,
        offset,
        room,
        cut,
    }
}

pub(super) fn targets(settings: &Settings, inner: Rect) -> Vec<(Rect, Target)> {
    if matches!(settings.edit, Some(Edit::Search { .. })) {
        return Vec::new();
    }
    let rows = rows(settings);
    let plan = plan(
        settings,
        &rows,
        usize::from(inner.width),
        usize::from(inner.height),
    );
    let (mut at, mut out) = (0_usize, Vec::new());
    for (block, height) in &plan.blocks {
        let end = at.saturating_add(*height);
        if let Block::Card(index) = block {
            let (from, to) = (
                at.max(plan.offset),
                end.min(plan.offset.saturating_add(plan.room)),
            );
            if from < to {
                let y = inner
                    .y
                    .saturating_add(2)
                    .saturating_add(u16::try_from(from.saturating_sub(plan.offset)).unwrap_or(0));
                let rect = Rect::new(
                    inner.x,
                    y,
                    inner.width,
                    u16::try_from(to.saturating_sub(from)).unwrap_or(1),
                );
                out.push((rect.intersection(inner), Target::Row(*index)));
            }
        }
        at = end;
    }
    out
}

fn full(spans: Vec<Span<'static>>, width: usize, base: Style) -> Line<'static> {
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    let mut spans = spans;
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
    Line::from(spans)
}

fn rule(theme: &Theme, width: usize, title: &str, note: &str) -> Line<'static> {
    let note = if note.is_empty() {
        String::new()
    } else {
        format!(" {note}")
    };
    let used = title.chars().count().saturating_add(note.chars().count());
    Line::from(vec![
        Span::styled(
            format!("  {title}"),
            theme.accent_style().add_modifier(Modifier::BOLD),
        ),
        Span::styled(note, theme.dim_style()),
        Span::styled(
            format!(
                " {}",
                "─".repeat(width.saturating_sub(used.saturating_add(5)))
            ),
            theme.dim_style(),
        ),
    ])
}

fn helpers_off(settings: &Settings) -> usize {
    OFF_WHEN_UNSET
        .iter()
        .filter(|(id, _)| {
            settings
                .rows
                .iter()
                .flatten()
                .any(|row| row.id == *id && row.value.is_null())
        })
        .count()
}

fn head(settings: &Settings, theme: &Theme) -> Vec<Line<'static>> {
    let off = helpers_off(settings);
    let status = match off {
        0 => Line::styled("  every helper is on", theme.dim_style()),
        1 => Line::styled(
            "  1 helper is off · pick a model for it to turn it on",
            Style::default().fg(theme.warning),
        ),
        n => Line::styled(
            format!("  {n} helpers are off · pick a model for each to turn it on"),
            Style::default().fg(theme.warning),
        ),
    };
    vec![
        Line::from(vec![
            Span::styled(
                "  Models",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled("   which AI does what", theme.dim_style()),
        ]),
        status,
        Line::default(),
    ]
}

fn toggle(settings: &Settings, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let more = settings
        .rows
        .iter()
        .flatten()
        .filter(|row| row.tab == TAB && row.id != PRIMARY && card_of(&row.id).is_none())
        .count();
    let line = if settings.advanced {
        rule(theme, width, "▾ ADVANCED", "a hides")
    } else {
        Line::styled(
            format!(
                "  ▸ Advanced · catalog, routing, rewriter tuning, custom providers · {more} more   a"
            ),
            theme.dim_style(),
        )
    };
    vec![line, Line::default()]
}

fn card_lines(
    settings: &Settings,
    theme: &Theme,
    width: usize,
    row: &SettingRow,
    selected: bool,
) -> Vec<Line<'static>> {
    let (mut value, state) = state_of(settings, row);
    let mut state = state;
    let mut editing = false;
    if selected {
        match &settings.edit {
            Some(Edit::Type(text)) => {
                value = format!("{text}▌");
                editing = true;
            }
            Some(Edit::Pick { options, cursor }) => {
                value = options
                    .get(*cursor)
                    .map_or_else(String::new, |pick| format!("‹ {pick} ›"));
                editing = true;
            }
            _ => {}
        }
    }
    if editing {
        state = State::Set;
    }
    let base = if selected {
        Style::default().bg(theme.selection_bg())
    } else {
        Style::default()
    };
    let accent = if state == State::Off {
        theme.warning
    } else {
        theme.accent
    };
    let bar = if selected { "▌" } else { " " };
    let lead = |text: &str| Span::styled(format!(" {bar} {text} "), base.fg(accent));
    let (dot, dot_color) = match state {
        State::Set => ("●", theme.success),
        State::Off => ("○", theme.warning),
        State::Default => ("●", theme.dim),
    };
    let name_style = if selected {
        base.fg(theme.text).add_modifier(Modifier::BOLD)
    } else {
        base.fg(theme.text)
    };
    let value_style = match state {
        _ if editing => base.fg(theme.accent).add_modifier(Modifier::BOLD),
        State::Set => base.fg(theme.accent),
        State::Off => base.fg(theme.warning).add_modifier(Modifier::BOLD),
        State::Default => base.patch(theme.dim_style()),
    };
    let cta = if selected && state == State::Off && !editing {
        "  ⏎"
    } else {
        ""
    };
    let room = width.saturating_sub(6);
    let mut out = vec![
        full(
            vec![
                Span::styled(format!(" {bar} "), base.fg(accent)),
                Span::styled(dot.to_owned(), base.fg(dot_color)),
                Span::styled(format!(" {}", title_of(row)), name_style),
            ],
            width,
            base,
        ),
        full(
            vec![
                lead(" "),
                Span::styled(
                    clip(&value, room.saturating_sub(cta.len()))
                        .trim_end()
                        .to_owned(),
                    value_style,
                ),
                Span::styled(cta.to_owned(), value_style),
            ],
            width,
            base,
        ),
    ];
    for line in why_lines(why_of(row), width) {
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        out.push(full(
            vec![lead(" "), Span::styled(text, base.patch(theme.dim_style()))],
            width,
            base,
        ));
    }
    out.push(Line::default());
    out
}

fn cards(settings: &Settings, theme: &Theme, width: usize, visible: usize) -> Vec<Line<'static>> {
    let rows = rows(settings);
    let plan = plan(settings, &rows, width, visible);
    let mut all: Vec<Line<'static>> = Vec::new();
    for (block, _) in &plan.blocks {
        match block {
            Block::Head => all.extend(head(settings, theme)),
            Block::Rule(group) => {
                let (title, note) = group.heading();
                all.push(rule(theme, width, title, note));
                all.push(Line::default());
            }
            Block::Toggle => all.extend(toggle(settings, theme, width)),
            Block::Card(index) => {
                if let Some(row) = rows.get(*index) {
                    all.extend(card_lines(
                        settings,
                        theme,
                        width,
                        row,
                        *index == settings.cursor,
                    ));
                }
            }
        }
    }
    let mut out: Vec<Line<'static>> = all.into_iter().skip(plan.offset).take(plan.room).collect();
    if plan.cut {
        out.push(Line::styled(
            format!(
                "  […] lines {}-{} of {} · ↑↓ to scroll",
                plan.offset.saturating_add(1),
                plan.offset.saturating_add(plan.room).min(plan.total),
                plan.total
            ),
            theme.dim_style(),
        ));
    }
    out
}

fn highlighted(route: &str, hits: &[usize], plain: Style, mark: Style) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut run_hit = false;
    for (at, ch) in route.chars().enumerate() {
        let hit = hits.binary_search(&at).is_ok();
        if hit != run_hit && !run.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut run),
                if run_hit { mark } else { plain },
            ));
        }
        run_hit = hit;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_hit { mark } else { plain }));
    }
    spans
}

fn picker(
    settings: &Settings,
    theme: &Theme,
    width: usize,
    (query, cursor): (&str, usize),
) -> Vec<Line<'static>> {
    let rows = rows(settings);
    let row = rows.get(settings.cursor);
    let mut out = vec![
        Line::default(),
        Line::from(vec![
            Span::styled(
                format!("  {}", row.map_or("", |row| title_of(row))),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  pick a model", theme.dim_style()),
        ]),
    ];
    for line in why_lines(row.map_or("", |row| why_of(row)), width) {
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        out.push(Line::styled(format!("  {text}"), theme.dim_style()));
    }
    out.push(Line::default());
    out.push(Line::from(vec![
        Span::styled("  ❯ ", theme.accent_style()),
        Span::styled(query.to_owned(), Style::default().fg(theme.text)),
        Span::styled("▌", theme.accent_style()),
    ]));
    out.push(Line::styled(
        format!("  {}", "─".repeat(width.saturating_sub(4))),
        theme.dim_style(),
    ));
    let found = search::hits(&settings.models, query);
    let (start, shown_rows) = yi_tui::popup::window(cursor, found.len());
    let mark = Style::default()
        .fg(theme.warning)
        .add_modifier(Modifier::BOLD);
    for (at, route) in found.iter().enumerate().skip(start).take(shown_rows) {
        let hits = yi_tui::fuzzy::match_query(query, route).map_or_else(Vec::new, |m| m.indices);
        let chosen = at == cursor;
        let base = if chosen {
            Style::default().bg(theme.selection_bg())
        } else {
            Style::default()
        };
        let plain = base.fg(if chosen { theme.accent } else { theme.text });
        let bar = Span::styled(if chosen { " ▌ " } else { "   " }, base.fg(theme.accent));
        let mut spans = vec![bar];
        spans.extend(highlighted(route, &hits, plain, base.patch(mark)));
        out.push(full(spans, width, base));
    }
    out.push(Line::styled(
        match (found.len(), settings.models.len()) {
            (0, _) => {
                "    no model matches · type provider/id to use one that is not listed".to_owned()
            }
            (n, all) if shown_rows < n => {
                format!("    … {n} of {all} models match · ↑↓ to reach the rest")
            }
            (n, _) => format!("    {n} models"),
        },
        theme.dim_style(),
    ));
    out
}

fn info(settings: &Settings, theme: &Theme) -> Line<'static> {
    if let Some(status) = &settings.status {
        return Line::styled(format!("  {status}"), Style::default().fg(theme.warning));
    }
    if let Some(busy) = &settings.busy {
        return Line::styled(format!("  working: {busy}…"), theme.dim_style());
    }
    match (&settings.edit, rows(settings).get(settings.cursor)) {
        (Some(Edit::Search { .. }), _) => Line::styled(
            "  saved to config.json, used by the next session",
            theme.dim_style(),
        ),
        (_, Some(row)) => Line::styled(
            format!(
                "  changes apply {}",
                yi_tui::manage::applies_text(row.applies)
            ),
            theme.dim_style(),
        ),
        _ => Line::default(),
    }
}

fn hint(settings: &Settings) -> &'static str {
    match &settings.edit {
        Some(Edit::Search { .. }) => "  ↑↓ choose · ⏎ save · esc back",
        Some(Edit::Type(_)) => "  type · ⏎ save · empty unsets · esc cancel",
        Some(Edit::Pick { .. }) => "  ↑↓ choose · ⏎ save · esc cancel",
        None => {
            let row = rows(settings).get(settings.cursor).copied();
            match (row.map(control), settings.advanced) {
                (Some(Control::Model), false) => {
                    "  ↑↓ move · ⏎ pick a model · u back to default · a advanced · ←→ tab"
                }
                (Some(Control::Model), true) => {
                    "  ↑↓ move · ⏎ pick a model · u back to default · a hide advanced · ←→ tab"
                }
                (Some(Control::Step), _) => {
                    "  ↑↓ move · space toggle · u unset · a advanced · ←→ tab"
                }
                (Some(Control::Pick(_)), _) => {
                    "  ↑↓ move · ⏎ choose · space next · u unset · a advanced · ←→ tab"
                }
                (Some(Control::Edit), _) => "  ↑↓ move · ⏎ edit · u unset · a advanced · ←→ tab",
                _ => "  ↑↓ move · ⏎ open config.json · a advanced · ←→ tab",
            }
        }
    }
}

/// Everything under the tab strip: the cards (or the model picker once one is open) and the
/// two footer lines.
pub(super) fn body(
    settings: &Settings,
    theme: &Theme,
    width: usize,
    visible: usize,
) -> Vec<Line<'static>> {
    let mut out = match &settings.edit {
        Some(Edit::Search { query, cursor }) => picker(settings, theme, width, (query, *cursor)),
        _ => cards(settings, theme, width, visible),
    };
    out.push(info(settings, theme));
    out.push(Line::styled(hint(settings), theme.dim_style()));
    out
}
