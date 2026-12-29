//! The Models tab: model roles drawn as cards grouped by job, each with a sentence saying what
//! it does, where every other tab is a table. `model` and `models.primary` are one card.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_types::settings::{OFF_WHEN_UNSET, SettingRow, off_when_unset};

use super::{
    Control, Edit, Settings, clip, control, effective, live_of, search, shown, shown_value,
};

use agent_client_protocol_schema::v2 as acp;

pub(super) const TAB: &str = "Models";
pub(super) const MAIN: &str = "model";
pub(super) const PRIMARY: &str = "models.primary";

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
            Self::Helpers => ("HELPERS", "side jobs · off until you pick a model"),
            Self::Search => ("SEARCH", ""),
            Self::Advanced => ("ADVANCED", ""),
        }
    }
}

struct Card {
    id: &'static str,
    group: Group,
    title: &'static str,
    why: &'static str,
}

const CARDS: [Card; 8] = [
    Card {
        id: MAIN,
        group: Group::Chat,
        title: "Main model",
        why: "The model every new session starts on. Pick one and you are set.",
    },
    Card {
        id: "thinking",
        group: Group::Chat,
        title: "Thinking",
        why: "How hard it reasons before it answers. Higher is slower and costs more.",
    },
    Card {
        id: "models.suggester",
        group: Group::Helpers,
        title: "Suggester",
        why: "Writes your next prompt for you when you pause after a turn.",
    },
    Card {
        id: "models.rewriter",
        group: Group::Helpers,
        title: "Rewriter",
        why: "Adds an improve button to the composer that restates your draft before you send it.",
    },
    Card {
        id: "models.selector",
        group: Group::Helpers,
        title: "Selector",
        why: "When a command prints too much, picks the lines that explain it instead of cutting blindly.",
    },
    Card {
        id: "models.advisor",
        group: Group::Helpers,
        title: "Advisor",
        why: "The model Yi asks for a second opinion on a plan, a design or a stuck fix. Pick one from another family than the primary.",
    },
    Card {
        id: "models.summarizer",
        group: Group::Helpers,
        title: "Summarizer",
        why: "Shrinks long sessions and names them. Cheap and fast is fine here.",
    },
    Card {
        id: "models.webSearch",
        group: Group::Search,
        title: "Web search model",
        why: "The model behind web search. Leave it unless search answers are poor.",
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

pub(super) fn active(settings: &Settings) -> bool {
    super::tab_name(settings.tab) == TAB && settings.rows.is_some() && settings.wizard.is_none()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Set,
    Off,
    Default,
}

fn state_of(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    row: &SettingRow,
) -> (String, State) {
    if let Some(live) = live_of(settings, options, row) {
        return (live, State::Set);
    }
    let value = effective(settings, row);
    if !value.is_null() {
        let text = if row.id == MAIN {
            shown_value(value)
        } else {
            shown(row)
        };
        return (text, State::Set);
    }
    if row.id == MAIN || off_when_unset(&row.id).is_some() {
        return ("Pick a model".to_owned(), State::Off);
    }
    let default = ["unset is ", "unset, "]
        .iter()
        .find_map(|lead| row.help.split_once(lead))
        .map(|(_, default)| format!("{default} (default)"));
    (default.unwrap_or_else(|| shown(row)), State::Default)
}

enum Block {
    Head,
    Rule(Group),
    Card(usize),
    Toggle,
}

fn why_lines(why: &str, width: usize) -> Vec<String> {
    let wrapped = yi_tui::wrap::wrap_line(&Line::raw(why), width.saturating_sub(5).max(1), "");
    let mut lines: Vec<String> = wrapped
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    if lines.len() > 3 {
        lines.truncate(3);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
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

pub(super) fn window(
    settings: &Settings,
    width: usize,
    visible: usize,
) -> (Vec<Option<usize>>, usize, usize) {
    let slots = slots(settings, width);
    let start = slots
        .iter()
        .position(|row| *row == Some(settings.cursor))
        .unwrap_or(0);
    let end = slots
        .iter()
        .rposition(|row| *row == Some(settings.cursor))
        .unwrap_or(start);
    let full = visible.saturating_sub(4);
    let room = full.saturating_sub(usize::from(slots.len() > full)).max(1);
    let first = crate::panes::first_row(end, room).min(start);
    (slots, first, room)
}

pub(super) fn slots(settings: &Settings, width: usize) -> Vec<Option<usize>> {
    blocks(&rows(settings), width)
        .into_iter()
        .flat_map(|(block, height)| {
            let row = match block {
                Block::Card(index) => Some(index),
                Block::Head | Block::Rule(_) | Block::Toggle => None,
            };
            std::iter::repeat_n(row, height)
        })
        .collect()
}

fn full(spans: Vec<Span<'static>>, width: usize, base: Style) -> Line<'static> {
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    let mut spans = spans;
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
    Line::from(spans)
}

fn rule(theme: &Theme, width: usize, title: &str, note: &str) -> Line<'static> {
    let room = width.saturating_sub(title.chars().count().saturating_add(6));
    let note = if note.is_empty() || room == 0 {
        String::new()
    } else {
        format!(" {}", clip(note, room).trim_end())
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

fn head(settings: &Settings, theme: &Theme, width: usize) -> Vec<Line<'static>> {
    let (text, style) = match helpers_off(settings) {
        0 => ("  every helper is on".to_owned(), theme.dim_style()),
        1 => (
            "  1 helper is off · pick a model to turn it on".to_owned(),
            Style::default().fg(theme.warning),
        ),
        n => (
            format!("  {n} helpers are off · pick a model to turn each on"),
            Style::default().fg(theme.warning),
        ),
    };
    let status = Line::styled(clip(&text, width), style);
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
            clip(
                &format!(
                    "  ▸ Advanced · catalog, routing, rewriter tuning, custom providers · {more} more   a"
                ),
                width,
            ),
            theme.dim_style(),
        )
    };
    vec![line, Line::default()]
}

fn card_lines(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    theme: &Theme,
    width: usize,
    row: &SettingRow,
    selected: bool,
) -> Vec<Line<'static>> {
    let (mut value, state) = state_of(settings, options, row);
    if live_of(settings, options, row).is_some() {
        value = format!("{value} · this session · default {}", shown(row));
    }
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
                    clip(&value, room.saturating_sub(cta.chars().count()))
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
    for text in why_lines(why_of(row), width) {
        out.push(full(
            vec![lead(" "), Span::styled(text, base.patch(theme.dim_style()))],
            width,
            base,
        ));
    }
    out.push(Line::default());
    out
}

fn cards(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    theme: &Theme,
    width: usize,
    visible: usize,
) -> Vec<Line<'static>> {
    let rows = rows(settings);
    let (slots, first, room) = window(settings, width, visible);
    let mut all: Vec<Line<'static>> = Vec::new();
    for (block, _) in &blocks(&rows, width) {
        match block {
            Block::Head => all.extend(head(settings, theme, width)),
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
                        options,
                        theme,
                        width,
                        row,
                        *index == settings.cursor,
                    ));
                }
            }
        }
    }
    let mut out: Vec<Line<'static>> = all.into_iter().skip(first).take(room).collect();
    if slots.len() > room {
        out.push(Line::styled(
            format!(
                "  […] lines {}-{} of {} · ↑↓ to scroll",
                first.saturating_add(1),
                first.saturating_add(room).min(slots.len()),
                slots.len()
            ),
            theme.dim_style(),
        ));
    }
    out
}

fn picker(
    settings: &Settings,
    theme: &Theme,
    (width, visible): (usize, usize),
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
    for text in why_lines(row.map_or("", |row| why_of(row)), width) {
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
    if !settings.asking.is_empty() {
        let asking = settings.asking.join(", ");
        let said = format!("  still asking {asking} · a full provider/id saves as typed");
        out.push(Line::styled(clip(&said, width), theme.dim_style()));
    }
    let typed = search::typed(settings, query);
    let above = usize::from(typed.is_some());
    if let Some(id) = typed {
        let (bar, base, fg) = if cursor == 0 {
            let lit = Style::default().bg(theme.selection_bg());
            (" ▌ ", lit, theme.accent)
        } else {
            ("   ", Style::default(), theme.text)
        };
        let spans = vec![
            Span::styled(bar, base.fg(theme.accent)),
            Span::styled(format!("{id} · as typed"), base.fg(fg)),
        ];
        out.push(full(spans, width, base));
    }
    let found = search::hits(&settings.models, query);
    let (_, most) = yi_tui::popup::window(0, found.len());
    let room = most.min(visible.saturating_sub(out.len().saturating_add(5)).max(1));
    let start = crate::panes::first_row(cursor.saturating_sub(above), room);
    let shown_rows = found.len().saturating_sub(start).min(room);
    let mark = Style::default()
        .fg(theme.warning)
        .add_modifier(Modifier::BOLD);
    for (at, route) in found.iter().enumerate().skip(start).take(shown_rows) {
        let hits = yi_tui::fuzzy::match_query(query, route).map_or_else(Vec::new, |m| m.indices);
        let chosen = at.saturating_add(above) == cursor;
        let base = if chosen {
            Style::default().bg(theme.selection_bg())
        } else {
            Style::default()
        };
        let plain = base.fg(if chosen { theme.accent } else { theme.text });
        let bar = Span::styled(if chosen { " ▌ " } else { "   " }, base.fg(theme.accent));
        let mut spans = vec![bar];
        spans.extend(yi_tui::model::highlighted_spans(
            route,
            &hits,
            usize::MAX,
            plain,
            base.patch(mark),
        ));
        out.push(full(spans, width, base));
    }
    let said = match (found.len(), settings.models.len()) {
        (0, 0) => "    no models listed · type a provider/id".to_owned(),
        (0, _) => "    no match · enter takes a typed provider/id".to_owned(),
        (n, all) if shown_rows < n => {
            format!("    … {n} of {all} models match · ↑↓ to reach the rest")
        }
        (n, _) => format!("    {n} models"),
    };
    out.push(Line::styled(clip(&said, width), theme.dim_style()));
    out
}

fn info(settings: &Settings, theme: &Theme, width: usize) -> Line<'static> {
    if let Some(status) = &settings.status {
        let said = clip(&format!("  {status}"), width);
        return Line::styled(said, Style::default().fg(theme.warning));
    }
    if let Some(busy) = &settings.busy {
        return Line::styled(
            clip(&format!("  working: {busy}…"), width),
            theme.dim_style(),
        );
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

fn hint(settings: &Settings) -> String {
    let keys = match &settings.edit {
        Some(Edit::Search { .. }) => return "  ↑↓ choose · ⏎ save · esc back".to_owned(),
        Some(Edit::Type(_)) => return "  type · ⏎ save · empty unsets · esc cancel".to_owned(),
        Some(Edit::Pick { .. }) => return "  ↑↓ choose · ⏎ save · esc cancel".to_owned(),
        None => match rows(settings).get(settings.cursor).copied().map(control) {
            Some(Control::Model) => "⏎ pick · u default",
            Some(Control::Step) => "space toggle · u unset",
            Some(Control::Pick(_)) => "⏎ choose · space next · u unset",
            Some(Control::Edit) => "⏎ edit · u unset",
            Some(Control::Theme | Control::Note) | None => "⏎ open config.json",
        },
    };
    let fold = if settings.advanced {
        "a hide advanced"
    } else {
        "a advanced"
    };
    format!("  ↑↓ move · {keys} · {fold} · ←→ tab")
}

/// Everything under the tab strip: the cards (or the model picker once one is open) and the
/// two footer lines.
pub(super) fn body(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    theme: &Theme,
    width: usize,
    visible: usize,
) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    out.extend(match &settings.edit {
        Some(Edit::Search { query, cursor }) => {
            picker(settings, theme, (width, visible), (query, *cursor))
        }
        _ => cards(settings, options, theme, width, visible),
    });
    out.push(info(settings, theme, width));
    out.push(Line::styled(
        clip(&hint(settings), width),
        theme.dim_style(),
    ));
    out
}
