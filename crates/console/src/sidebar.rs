//! The rail and the full sidebar: pinned sessions, then one foldable group per workspace.
use ratatui::Frame;
use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;
use yi_tui::colors::{Theme, accent_rgb, leaf_name, name_tile, tile_style_at};

use crate::app::{App, Ask, Pending, RequestKind};
use crate::avatar::Placement;
use crate::client::Outbound;
use crate::keys::{self, Action};
use crate::model::{
    ConsoleState, Group, Mode, Painted, SessionId, SessionRow, SessionStatus, SidebarMode, Slot,
    Zone, now_ms,
};
use crate::render::Hit;
use crate::render::{NAME_WIDTH, status_style};
use yi_tui::orb::OrbState;
use yi_tui::port::SessionPort;
use yi_types::status_mark::{PIN_MARK, StatusMark};
use yi_types::subagent::{ChildFlag, ChildStatus, ChildUpdate};

impl ConsoleState {
    pub fn cycle_zone(&mut self) {
        match self.zone {
            Zone::Sidebar => self.focus_panes(),
            Zone::Panes if self.sidebar == SidebarMode::Hidden => self.focus_panes(),
            Zone::Panes => self.zone = Zone::Sidebar,
        }
    }

    pub fn focus_panes(&mut self) {
        self.zone = Zone::Panes;
        self.sidebar_focus = false;
    }

    pub(crate) fn cycle_sidebar(&mut self) {
        let was_hidden = self.sidebar == SidebarMode::Hidden;
        let held = self.zone == Zone::Sidebar;
        let return_focus = self.sidebar_focus;
        self.sidebar = self.sidebar.next();
        self.header = None;
        self.settle_visible();
        if self.sidebar == SidebarMode::Hidden {
            self.focus_panes();
            self.sidebar_focus = held;
        } else if was_hidden && return_focus {
            self.zone = Zone::Sidebar;
            self.sidebar_focus = false;
        }
    }
}

pub struct SidebarRow {
    pub index: Option<usize>,
    pub line: Line<'static>,
    pub avatar: Option<Placement>,
    pub control: Option<Hit>,
}

impl SidebarRow {
    fn plain(index: Option<usize>, line: Line<'static>) -> Self {
        Self {
            index,
            line,
            avatar: None,
            control: None,
        }
    }
}

fn avatar_at(
    col: u16,
    rows: u16,
    key: &str,
    hue: usize,
    state: Option<OrbState>,
) -> Option<Placement> {
    Some(Placement {
        col,
        row: 0,
        cols: rows * 2,
        rows,
        key: key.to_owned(),
        seed: key.to_owned(),
        accent: accent_rgb(hue),
        state,
        art: crate::avatar::Art::Identicon,
    })
}

fn motion_of(app: &App, id: &SessionId, row: &SessionRow) -> Option<OrbState> {
    let live = app.state.chat(id).and_then(|chat| chat.app.orb_state());
    match row.status {
        SessionStatus::Working => live.or(Some(OrbState::Working)),
        SessionStatus::Blocked => Some(OrbState::Listening),
        SessionStatus::DoneUnseen | SessionStatus::Idle | SessionStatus::Unknown => None,
    }
}

/// The state line and whether it carries news: a status that is not idle, a red gate, a todo
/// list or a claimed question. Invariant: an idle row without news is drawn as one row.
fn detail(app: &App, id: &SessionId, row: &SessionRow, now: u64) -> (String, bool) {
    let chat = app.state.chat(id);
    let doing = match row.status {
        SessionStatus::Blocked => "needs your answer".to_owned(),
        SessionStatus::DoneUnseen => "done".to_owned(),
        SessionStatus::Working => chat
            .and_then(|chat| chat.app.working_label())
            .unwrap_or_else(|| "working".to_owned()),
        SessionStatus::Idle | SessionStatus::Unknown => "idle".to_owned(),
    };
    let mut news = !matches!(row.status, SessionStatus::Idle | SessionStatus::Unknown);
    let mut parts = vec![doing];
    if chat.is_some_and(|chat| chat.app.gate_red()) {
        parts.insert(0, "gate red".to_owned());
        news = true;
    }
    if let Some(todos) = chat.and_then(|chat| chat.port.todo_list()) {
        let progress = todos.progress();
        if progress.total > 0 {
            parts.push(format!("{}/{}", progress.done, progress.total));
            news = true;
        }
    }
    let claimed = chat
        .and_then(|chat| chat.port.claims(false))
        .map_or(0, |claims| {
            claims.iter().filter(|c| c.observed.is_none()).count()
        });
    if claimed > 0 {
        parts.push(format!("{claimed} unchecked"));
        news = true;
    }
    let then = row.recency();
    if then > 0 {
        parts.push(age(now.saturating_sub(then) / 1000));
    }
    (parts.join(" · "), news)
}

pub(crate) fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// Incident: the blank that stands in for a tile under a kitty avatar carried no style, so a
/// selected row wore a dark square where every other span wore the row's own ground.
fn tile_span(app: &App, text: String, hue: usize, ground: Style) -> Span<'static> {
    if app.kitty {
        Span::styled(" ".repeat(text.chars().count()), ground)
    } else {
        Span::styled(text, tile_style_at(hue))
    }
}

fn fade(line: &mut Line<'static>, level: usize, theme: &Theme) {
    let mut style = theme.dim_style();
    if level > 1 {
        style = style.add_modifier(Modifier::DIM);
    }
    for span in &mut line.spans {
        span.style = span.style.patch(style);
    }
}

pub const RAIL_CAP: usize = 9;

const NAME_FLOOR: usize = 10;

/// Incident: a fixed twenty-column name padded short names out to a gap wider than they are.
fn name_cols(app: &App) -> usize {
    let roots = app
        .state
        .roots()
        .into_iter()
        .map(|root| drawn_width(root.rsplit('/').next().unwrap_or(&root)));
    app.state
        .visible_rows()
        .into_iter()
        .filter_map(|index| app.state.order.get(index))
        .filter_map(|id| {
            let row = app.state.sessions.get(id)?;
            let (children, _) = shown_children(app, id);
            children
                .into_iter()
                .map(|child| drawn_width(leaf_name(&child.name)))
                .chain(std::iter::once(drawn_width(&row.label())))
                .max()
        })
        .chain(roots)
        .max()
        .unwrap_or(0)
        .clamp(NAME_FLOOR, NAME_WIDTH)
        .max(app.state.sidebar_cols)
}

pub fn width(app: &mut App) -> u16 {
    match app.state.sidebar {
        SidebarMode::Hidden => 0,
        SidebarMode::Rail => 8,
        SidebarMode::Full => {
            // Incident: narrowing as a turn's children cleared re-wrapped every pane mid-turn.
            app.state.sidebar_cols = name_cols(app);
            u16::try_from(app.state.sidebar_cols.saturating_add(8)).unwrap_or(u16::MAX)
        }
    }
}

pub(crate) fn rail_style(app: &App, theme: &Theme) -> ratatui::style::Style {
    if app.state.zone == Zone::Sidebar || matches!(app.state.mode, Mode::Prefix) {
        theme.accent_style()
    } else {
        theme.dim_style()
    }
}

fn flush_right(left: &str, right: &str, width: usize) -> String {
    let room = width.saturating_sub(drawn_width(right));
    format!("{}{right}", pad_cells(left, room))
}

fn control_row(text: String, style: Style, control: Hit) -> SidebarRow {
    SidebarRow {
        control: Some(control),
        ..SidebarRow::plain(None, Line::styled(text, style))
    }
}

fn group_header(
    app: &App,
    root: &str,
    rows: &[usize],
    folded: bool,
    is_cursor: bool,
    width: usize,
    theme: &Theme,
) -> SidebarRow {
    let label = root.rsplit('/').next().unwrap_or(root);
    let mut tail = vec![
        Span::styled(format!(" {}", rows.len()), theme.dim_style()),
        Span::styled(
            if folded { " ▸" } else { " ▾" }.to_owned(),
            theme.dim_style(),
        ),
    ];
    // Invariant: a fold must not hide a session that needs you; a red gate ranks need 2, so
    // the mark reads need_of, the same rank the group's sort uses.
    let worst = rows
        .iter()
        .filter_map(|index| app.state.order.get(*index))
        .filter_map(|id| app.state.sessions.get(id))
        .map(|row| (app.state.need_of(row), row))
        .min_by_key(|(need, _)| *need)
        .filter(|(need, _)| folded && *need <= 2);
    if let Some((_, worst)) = worst {
        tail.push(Span::styled(
            format!(" {}", worst.status.glyph()),
            status_style(theme, worst.status),
        ));
    }
    let tail_cols: usize = tail.iter().map(|span| drawn_width(&span.content)).sum();
    let room = width.saturating_sub(tail_cols.saturating_add(4));
    let name = pad_cells(label, drawn_width(label).min(room));
    let pad = room.saturating_sub(drawn_width(&name));
    let mut spans = vec![Span::styled(format!(" {name}"), theme.muted_style())];
    spans.extend(tail);
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(Span::styled("  +".to_owned(), theme.dim_style()));
    if is_cursor {
        for span in &mut spans {
            span.style = span.style.bg(theme.selection_bg());
        }
    }
    SidebarRow {
        control: Some(Hit::Fold(root.to_owned())),
        ..SidebarRow::plain(None, Line::from(spans))
    }
}

/// Invariant: the `+` is the header's last span, so the hit column is read back from the
/// drawn line and cannot drift from the glyph the row paints.
pub(crate) fn plus_split(line: &Line<'_>) -> (usize, usize) {
    let total: usize = line
        .spans
        .iter()
        .map(|span| drawn_width(&span.content))
        .sum();
    let plus = line
        .spans
        .last()
        .map_or(0, |span| drawn_width(&span.content));
    (total.saturating_sub(plus), plus)
}

/// What the sidebar remembers beside the sessions: how far the wheel scrolled it (while the cursor
/// stays where it was), the inline search, and the order the owner gave the projects.
#[derive(Default)]
pub struct SideUi {
    pub(crate) scroll: Option<(usize, Slot)>,
    pub(crate) query: Option<String>,
    pub(crate) order: Vec<String>,
    /// The order config holds as far as this console knows: what a move is made over.
    pub(crate) saved: Vec<String>,
}

/// The groups in the owner's project order, and under an inline search only the sessions it matches
/// (unfolded, and with no group left empty).
pub(crate) fn refine(state: &crate::model::ConsoleState, mut groups: Vec<Group>) -> Vec<Group> {
    let place = |root: &str| state.side.order.iter().position(|known| known == root);
    groups.sort_by_key(|group| {
        group
            .root
            .as_deref()
            .map(|root| place(root).unwrap_or(usize::MAX))
    });
    let Some(query) = state
        .side
        .query
        .as_deref()
        .filter(|query| !query.is_empty())
    else {
        return groups;
    };
    let query = query.to_lowercase();
    for group in &mut groups {
        group.rows.retain(|index| {
            state
                .order
                .get(*index)
                .and_then(|id| state.sessions.get(id))
                .is_some_and(|row| row.label().to_lowercase().contains(&query))
        });
        group.folded = false;
    }
    groups.retain(|group| !group.rows.is_empty());
    groups
}

pub(crate) fn project_roots(state: &crate::model::ConsoleState) -> Vec<String> {
    let mut roots = state.roots();
    roots.sort_by_key(|root| {
        state
            .side
            .order
            .iter()
            .position(|known| known == root)
            .unwrap_or(usize::MAX)
    });
    roots
}

/// Every root the saved order names, in its place, then the live roots it does not name: a
/// directory with no sessions right now keeps its slot until the person moves it.
pub(crate) fn saved_order(state: &crate::model::ConsoleState) -> Vec<String> {
    let mut order = state.side.order.clone();
    order.extend(
        project_roots(state)
            .into_iter()
            .filter(|root| !state.side.order.contains(root)),
    );
    let mut seen = std::collections::HashSet::new();
    order.retain(|root| seen.insert(root.clone()));
    order
}

/// Move project `root` to where `to` is in the painted order of projects.
pub(crate) fn move_group(state: &mut crate::model::ConsoleState, root: &str, to: &str) {
    let painted = project_roots(state);
    if !painted.iter().any(|known| known == root) || !painted.iter().any(|known| known == to) {
        return;
    }
    let mut order = saved_order(state);
    let (Some(from), Some(at)) = (
        order.iter().position(|known| known == root),
        order.iter().position(|known| known == to),
    ) else {
        return;
    };
    let moved = order.remove(from);
    order.insert(at, moved);
    state.side.order = order;
}

pub fn sidebar_lines(app: &App, theme: &Theme, height: u16) -> Vec<SidebarRow> {
    let (rows, side) = (all_rows(app, theme), &app.state.side);
    window_rows(
        rows,
        height,
        (&app.state.cursor(), side.scroll.as_ref()),
        theme,
    )
}

/// Rows the wheel moves the sidebar by, and the top row after a wheel notch of `delta` rows.
pub(crate) fn scrolled(app: &App, height: u16, delta: isize) -> Option<(usize, Slot)> {
    let rows = all_rows(app, &app.theme);
    let visible = usize::from(height);
    let cursor = app.state.cursor();
    let max = rows.len().checked_sub(visible).filter(|max| *max > 0)?;
    let top = window_start(&rows, visible, &cursor, app.state.side.scroll.as_ref());
    Some((
        top.saturating_add_signed(delta.saturating_neg()).min(max),
        cursor,
    ))
}

fn all_rows(app: &App, theme: &Theme) -> Vec<SidebarRow> {
    if app.state.sidebar == SidebarMode::Hidden {
        return Vec::new();
    }
    let mut rows = Vec::new();
    let rail = app.state.sidebar == SidebarMode::Rail;
    let mut beyond = 0_usize;
    let focused = app.state.focused_session();
    let now = now_ms();
    let mut slot = 0_usize;
    let cols = name_cols(app);
    let width = cols.saturating_add(8);
    let cursor = app.state.cursor();
    let on_sidebar = app.state.zone == Zone::Sidebar;
    if !rail {
        let chord = |action| keys::chord_for(action, app.cmd_hints);
        let text = theme.muted_style();
        let new = flush_right(" + New session", chord(Action::NewSession), width);
        let chip = Style::default()
            .fg(theme.muted)
            .add_modifier(Modifier::REVERSED);
        rows.push(control_row(
            new,
            chip.add_modifier(Modifier::BOLD),
            Hit::New(None),
        ));
        let (label, style) = match &app.state.side.query {
            Some(query) => (format!(" ⌕ {query}▏"), Style::default().fg(theme.text)),
            None => (" ⌕ Search".to_owned(), text),
        };
        rows.push(control_row(pad_cells(&label, width), style, Hit::Search));
    }
    let groups = app.state.groups();
    let mut pinned_head = false;
    let mut last_group: Option<&Group> = None;
    for entry in app.state.painted(&groups) {
        match entry {
            Painted::Header(root, group) => {
                let is_cursor =
                    on_sidebar && matches!(&cursor, Slot::Group(drawn) if drawn == root);
                let header = group_header(
                    app,
                    root,
                    &group.rows,
                    group.folded,
                    is_cursor,
                    width,
                    theme,
                );
                rows.push(header);
            }
            Painted::Row(group, index) => {
                let Some(id) = app.state.order.get(index) else {
                    continue;
                };
                let Some(row) = app.state.sessions.get(id) else {
                    continue;
                };
                let is_focused = focused.as_ref() == Some(id);
                let is_cursor = on_sidebar && cursor == Slot::Row(index);
                if rail {
                    if slot >= RAIL_CAP {
                        beyond = beyond.saturating_add(1);
                        continue;
                    }
                    if slot > 0 && !last_group.is_some_and(|last| std::ptr::eq(last, group)) {
                        rows.push(SidebarRow::plain(None, Line::raw("")));
                    }
                } else if group.root.is_none() && !pinned_head {
                    pinned_head = true;
                    rows.push(pinned_header(group.rows.len(), theme));
                }
                last_group = Some(group);
                slot = slot.saturating_add(1);
                rows.extend(session_rows(
                    app,
                    theme,
                    (index, id, row),
                    (is_focused, is_cursor),
                    (slot, cols, now),
                ));
            }
        }
    }
    if beyond > 0 {
        rows.push(SidebarRow::plain(
            None,
            Line::styled(format!("  +{beyond}"), theme.dim_style()),
        ));
    }
    if app.state.side.query.is_some() && !rows.iter().any(|row| row.index.is_some()) {
        rows.push(SidebarRow::plain(
            None,
            Line::styled(" no session matches", theme.dim_style()),
        ));
    }
    rows
}

fn pinned_header(pinned: usize, theme: &Theme) -> SidebarRow {
    let style = theme.dim_style();
    SidebarRow::plain(None, Line::styled(format!(" PINNED {pinned}"), style))
}

fn session_rows(
    app: &App,
    theme: &Theme,
    (index, id, row): (usize, &SessionId, &SessionRow),
    (is_focused, is_cursor): (bool, bool),
    (slot, cols, now): (usize, usize, u64),
) -> Vec<SidebarRow> {
    let rail = app.state.sidebar == SidebarMode::Rail;
    let mut rows = Vec::new();
    let label = app.state.name_shown(row, app.clock.now());
    let row_bg = if is_cursor {
        Some(theme.selection_bg())
    } else if is_focused && !rail {
        Some(theme.active_row_bg())
    } else {
        None
    };
    let on_row = |style: Style| row_bg.map_or(style, |bg| style.bg(bg));
    let number = if is_cursor {
        theme.muted_style()
    } else if is_focused {
        Style::default().fg(theme.text)
    } else {
        theme.dim_style()
    };
    let slot_text = if slot <= 9 {
        format!("{slot:<2}")
    } else {
        "  ".to_owned()
    };
    let (state, news) = detail(app, id, row, now);
    let state_rows = if is_focused || news { 2 } else { 1 };
    let hue = app.accent_of(&id.0, crate::avatar::hue_seed(row));
    if rail {
        rows.push(SidebarRow {
            index: Some(index),
            line: Line::from(vec![
                Span::styled(slot_text, on_row(number)),
                tile_span(app, name_tile(row.seed()), hue, on_row(Style::default())),
                Span::styled("  ".to_owned(), on_row(Style::default())),
                Span::styled(
                    row.status.glyph().to_owned(),
                    on_row(status_style(theme, row.status)),
                ),
            ]),
            avatar: avatar_at(2, 2, &id.0, hue, motion_of(app, id, row)),
            control: None,
        });
        rows.push(SidebarRow::plain(
            Some(index),
            Line::from(Span::styled(" ".repeat(7), on_row(Style::default()))),
        ));
        rows.extend(child_rows(app, id, theme, true, cols));
        return rows;
    }
    let mut spans = vec![
        Span::styled(slot_text, on_row(number)),
        tile_span(app, name_tile(row.seed()), hue, on_row(Style::default())),
        Span::styled(" ".to_owned(), on_row(Style::default())),
        Span::styled(
            row.status.glyph().to_owned(),
            on_row(status_style(theme, row.status)),
        ),
    ];
    let name_style = if is_focused {
        theme.accent_style()
    } else {
        Style::default().fg(theme.text)
    };
    let tail = if row.attached { "·" } else { " " };
    let icon = spans.pop();
    spans.pop();
    spans.push(Span::styled("  ".to_owned(), on_row(Style::default())));
    let pin = row.pinned.map_or(String::new(), |_| format!(" {PIN_MARK}"));
    let named = pad_cells(&label, cols.saturating_sub(pin.width()));
    spans.push(Span::styled(named, on_row(name_style)));
    spans.push(Span::styled(pin, on_row(theme.dim_style())));
    spans.push(Span::styled(" ".to_owned(), on_row(Style::default())));
    spans.extend(icon);
    spans.push(Span::styled(tail.to_owned(), on_row(theme.dim_style())));
    rows.push(SidebarRow {
        index: Some(index),
        line: Line::from(spans),
        avatar: avatar_at(2, state_rows, &id.0, hue, motion_of(app, id, row)),
        control: None,
    });
    if state_rows == 2 {
        let text: String = state.chars().take(cols.saturating_add(2)).collect();
        let used = 6_usize.saturating_add(drawn_width(&text));
        let pad = cols.saturating_add(8).saturating_sub(used);
        rows.push(SidebarRow::plain(
            Some(index),
            Line::from(vec![
                Span::styled(" ".repeat(6), on_row(Style::default())),
                Span::styled(text, on_row(theme.dim_style())),
                Span::styled(" ".repeat(pad), on_row(Style::default())),
            ]),
        ));
    }
    rows.extend(child_rows(app, id, theme, false, cols));
    rows
}

/// The cells `text` takes once its control characters are dropped, as `pad_cells` draws it.
fn drawn_width(text: &str) -> usize {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .width()
}

/// `text` without control characters, cut and padded to exactly `cols` drawn cells: `⚠️`
/// is 1 + 0 cells a character at a time but 2 as a string, so it measures the string.
fn pad_cells(text: &str, cols: usize) -> String {
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        out.push(c);
        if out.width() > cols {
            out.pop();
            break;
        }
    }
    out.push_str(&" ".repeat(cols.saturating_sub(out.width())));
    out
}

/// What a child's row says, in the session vocabulary.
fn child_mark(child: &ChildUpdate) -> StatusMark {
    match (&child.status, &child.flag) {
        (ChildStatus::Error, _) => StatusMark::Failed,
        (ChildStatus::Running, Some(ChildFlag::NeedsYou { .. })) => StatusMark::NeedsYou,
        (ChildStatus::Running, Some(ChildFlag::Stuck { .. })) => StatusMark::Stuck,
        (ChildStatus::Completed, _) => StatusMark::Idle,
        (ChildStatus::Running | ChildStatus::Other(_), _) => StatusMark::Working,
    }
}

/// A child's glyph takes the colour a session with the same mark wears.
fn mark_style(mark: StatusMark, theme: &Theme) -> Style {
    match mark {
        StatusMark::NeedsYou => status_style(theme, SessionStatus::Blocked),
        StatusMark::Working => status_style(theme, SessionStatus::Working),
        StatusMark::DoneUnseen => status_style(theme, SessionStatus::DoneUnseen),
        StatusMark::Idle => status_style(theme, SessionStatus::Idle),
        StatusMark::Unknown => status_style(theme, SessionStatus::Unknown),
        StatusMark::Failed => Style::default().fg(theme.error),
        StatusMark::Stuck => Style::default().fg(theme.warning),
    }
}

/// The children worth a row, most in need first, and how many more there are: a child that
/// needs you is never hidden behind three finished ones.
fn shown_children<'a>(app: &'a App, id: &SessionId) -> (Vec<&'a ChildUpdate>, usize) {
    let mut children: Vec<&ChildUpdate> =
        app.state.children.get(id).into_iter().flatten().collect();
    children.sort_by_key(|child| match child_mark(child) {
        StatusMark::NeedsYou => 0,
        StatusMark::Failed => 1,
        StatusMark::Stuck => 2,
        StatusMark::Working | StatusMark::DoneUnseen | StatusMark::Unknown => 3,
        StatusMark::Idle => 4,
    });
    let evicted = app
        .state
        .children_evicted
        .get(id)
        .map_or(0, |gone| gone.len());
    let more = children
        .len()
        .saturating_add(evicted)
        .saturating_sub(CHILD_ROWS);
    children.truncate(CHILD_ROWS);
    (children, more)
}

const CHILD_ROWS: usize = 3;

/// Children hang off their session on `├`/`└` at column 2, the glyph in the session glyph
/// column (6 on the rail, `cols + 7` in full); past three, the last row counts the rest.
fn child_rows(
    app: &App,
    id: &SessionId,
    theme: &Theme,
    rail: bool,
    cols: usize,
) -> Vec<SidebarRow> {
    let (children, more) = shown_children(app, id);
    let last = (more == 0).then(|| children.len().saturating_sub(1));
    let mut rows = Vec::new();
    for (index, child) in children.into_iter().enumerate() {
        let mark = child_mark(child);
        let connector = if Some(index) == last {
            "  └"
        } else {
            "  ├"
        };
        let name = leaf_name(&child.name);
        let parent_seed = app
            .state
            .sessions
            .get(id)
            .map_or(id.0.as_str(), crate::avatar::hue_seed);
        let hue = app.accent_of(&id.0, parent_seed);
        let mut spans = vec![
            Span::styled(connector.to_owned(), theme.dim_style()),
            tile_span(app, name_tile(name), hue, Style::default()),
            Span::raw(" "),
        ];
        if !rail {
            spans.push(Span::styled(pad_cells(name, cols), theme.dim_style()));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(
            mark.glyph().to_owned(),
            mark_style(mark, theme),
        ));
        rows.push(SidebarRow {
            index: None,
            line: Line::from(spans),
            avatar: avatar_at(3, 1, child.id.as_str(), hue, None),
            control: None,
        });
    }
    if more > 0 {
        let label = if rail {
            format!("  └ +{more}")
        } else {
            format!("  └ +{more} more")
        };
        rows.push(SidebarRow::plain(
            None,
            Line::styled(label, theme.dim_style()),
        ));
    }
    rows
}

/// The first row of the window: where the wheel left it while the cursor has not moved since,
/// else the one that keeps the cursor on screen.
fn window_start(
    rows: &[SidebarRow],
    visible: usize,
    cursor: &Slot,
    scroll: Option<&(usize, Slot)>,
) -> usize {
    let last = rows.len().saturating_sub(visible);
    if let Some((top, held)) = scroll
        && held == cursor
    {
        return (*top).min(last);
    }
    let at = rows
        .iter()
        .position(|row| match cursor {
            Slot::Row(index) => row.index == Some(*index),
            Slot::Group(root) => matches!(&row.control, Some(Hit::Fold(drawn)) if drawn == root),
        })
        .unwrap_or(0);
    crate::panes::first_row(at, visible)
}

/// The rows that fit, faded two deep at a cut edge.
fn window_rows(
    rows: Vec<SidebarRow>,
    height: u16,
    (cursor, scroll): (&Slot, Option<&(usize, Slot)>),
    theme: &Theme,
) -> Vec<SidebarRow> {
    let visible = usize::from(height);
    if visible == 0 || rows.len() <= visible {
        return rows;
    }
    let start = window_start(&rows, visible, cursor, scroll);
    let end = start.saturating_add(visible).min(rows.len());
    let below = end < rows.len();
    let mut rows = rows;
    let mut window: Vec<SidebarRow> = rows.drain(start..end).collect();
    let last = window.len().saturating_sub(1);
    for (offset, row) in window.iter_mut().enumerate() {
        let from_bottom = last.saturating_sub(offset);
        let level = if start > 0 && offset < 2 {
            2_usize.saturating_sub(offset)
        } else if below && from_bottom < 2 {
            2_usize.saturating_sub(from_bottom)
        } else {
            0
        };
        if level > 0 {
            fade(&mut row.line, level, theme);
        }
    }
    window
}

pub(crate) fn render_sidebar(app: &App, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let rows = sidebar_lines(app, theme, area.height);
    let lines: Vec<Line<'static>> = rows.iter().map(|row| row.line.clone()).collect();
    frame.render_widget(Paragraph::new(lines), area);
    if app.state.sidebar == SidebarMode::Rail {
        let style = rail_style(app, theme);
        let focused = app
            .state
            .focused_session()
            .and_then(|id| app.state.order.iter().position(|row| *row == id));
        let x = area.x.saturating_add(area.width).saturating_sub(1);
        let buffer = frame.buffer_mut();
        for (offset, row) in rows.iter().enumerate() {
            let Some(y) = u16::try_from(offset)
                .ok()
                .and_then(|o| area.y.checked_add(o))
            else {
                break;
            };
            if y >= area.bottom() {
                break;
            }
            let in_front = row.index.is_some() && row.index == focused;
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol(if in_front { "┃" } else { "│" });
                cell.set_style(if in_front {
                    theme.accent_style()
                } else {
                    style
                });
            }
        }
        for y in area
            .y
            .saturating_add(u16::try_from(rows.len()).unwrap_or(0))..area.bottom()
        {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol("│");
                cell.set_style(style);
            }
        }
    }
}

const ORDER: &str = "console.projectOrder";

impl App {
    /// The project order as the sidebar lists it, written to config so the next console starts in it.
    pub(crate) fn save_order(&mut self, outbound: &Outbound) {
        let roots = saved_order(&self.state);
        let was = std::mem::replace(&mut self.state.side.saved, roots.clone());
        let params = serde_json::json!({"id": ORDER, "value": roots, "was": was});
        self.save_side(outbound, params);
    }

    pub(crate) fn save_side(&mut self, outbound: &Outbound, params: serde_json::Value) {
        let kind = RequestKind::Sidebar(Ask::Save);
        self.send_request(outbound, kind, "_yi/set_default", params);
    }

    /// The order config holds, once no later move is on its way. A move refused or never
    /// answered has it read again and shown, since the next move is judged against it.
    pub(crate) fn absorb_sidebar(
        &mut self,
        outbound: &Outbound,
        ask: Ask,
        reply: &serde_json::Value,
    ) {
        if let Some(why) = reply.pointer("/error/message").and_then(|why| why.as_str()) {
            self.note(why);
            if ask == Ask::Save {
                let all = serde_json::json!({});
                self.send_request(
                    outbound,
                    RequestKind::Sidebar(Ask::Read),
                    "_yi/settings",
                    all,
                );
            }
            return;
        }
        let saves = |other: &Pending| other.kind == RequestKind::Sidebar(Ask::Save);
        if self.pending.values().any(saves) {
            return;
        }
        let rows = reply
            .pointer("/result/rows")
            .and_then(|rows| rows.as_array());
        let row = rows.and_then(|rows| rows.iter().find(|row| row["id"] == ORDER));
        let Some(row) = row else { return };
        let named = row["value"].as_array().into_iter().flatten();
        let named = named.filter_map(|root| root.as_str().map(str::to_owned));
        self.state.side.saved = named.collect();
        self.state.side.order.clone_from(&self.state.side.saved);
        self.dirty = true;
    }

    /// The wheel over the sidebar slides its rows; the cursor stays where it was.
    pub(crate) fn scroll_sidebar(&mut self, delta: isize) {
        let height = self.hits.as_ref().map_or(0, |hits| hits.sidebar_height);
        if let Some(next) = scrolled(self, height, delta) {
            self.state.side.scroll = Some(next);
            self.dirty = true;
        }
    }

    /// The Search row turns into an input: typing filters the sessions, esc ends it.
    pub(crate) fn begin_search(&mut self) {
        self.state.side.query = Some(String::new());
        self.state.side.scroll = None;
        self.dirty = true;
    }

    /// Keys while the inline search is up. True when it took the key.
    pub(super) fn search_key(
        &mut self,
        outbound: &crate::client::Outbound,
        key: ratatui::crossterm::event::KeyEvent,
    ) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let Some(query) = self.state.side.query.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => self.state.side.query = None,
            KeyCode::Char(c) if !c.is_control() => query.push(c),
            KeyCode::Backspace => {
                query.pop();
            }
            KeyCode::Up | KeyCode::Down => self.state.move_cursor(key.code == KeyCode::Down),
            KeyCode::Enter => {
                self.state.side.query = None;
                self.state.settle_visible();
                self.open_selected(outbound);
            }
            _ => return true,
        }
        self.state.side.scroll = None;
        self.state.settle_visible();
        self.dirty = true;
        true
    }

    pub(super) fn keys_held(&self) -> bool {
        self.state.snap.is_some() || self.state.side.query.is_some() || self.files_focused()
    }

    /// Panels have the keys while a drag is up (any key cancels it), the search is up or the tree
    /// is focused. A chord the keys table binds stays the table's reader while the search is up.
    pub(super) fn held_key(&mut self, outbound: &Outbound, key: KeyEvent) {
        if self.state.side.query.is_some()
            && let Some(action @ (Action::Shift(_) | Action::Snap(_))) = keys::direct(&key)
        {
            self.apply_action(outbound, action);
            self.state.side.scroll = None;
            self.state.settle_visible();
            self.dirty = true;
            return;
        }
        if self.search_key(outbound, key) {
            return;
        }
        if self.state.snap.take().is_some() {
            self.dirty = true;
            return;
        }
        self.files_key(key);
    }
}
impl From<yi_types::config::SidebarState> for crate::model::SidebarMode {
    fn from(state: yi_types::config::SidebarState) -> Self {
        match state {
            yi_types::config::SidebarState::Rail => Self::Rail,
            yi_types::config::SidebarState::Full => Self::Full,
            yi_types::config::SidebarState::Hidden => Self::Hidden,
        }
    }
}
