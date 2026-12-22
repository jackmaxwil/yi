//! Pane chrome: borders, title chips, scroll thumbs and close buttons, and the controls drawn as
//! kitty images (gear, closers, keycaps) rastered at the terminal's own cell pixels.
use std::collections::HashMap;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yi_tui::colors::{ColorTier, Theme};

use crate::app::App;
use crate::keys;
use crate::model::{Link, SessionStatus, SidebarMode};
use crate::render::{GEAR, Hits, PaneView, ViewState};

const GEAR_COLS: u16 = 4;
const GEAR_ROWS: u16 = 3;

/// An unfocused panel one step down. The terminal's own faint halves every colour and read as
/// dark; truecolor cells go to three quarters and the default ink to `dim`, other tiers keep faint.
pub(crate) fn soften(buffer: &mut ratatui::buffer::Buffer, rect: Rect, theme: &Theme) {
    let truecolor = theme.tier == ColorTier::TrueColor;
    let quarter = |c: u8| u8::try_from(u16::from(c) * 3 / 4).unwrap_or(c);
    for at in rect.intersection(buffer.area).positions() {
        let Some(cell) = buffer.cell_mut(at) else {
            continue;
        };
        match cell.fg {
            Color::Rgb(r, g, b) if truecolor => {
                cell.fg = Color::Rgb(quarter(r), quarter(g), quarter(b))
            }
            Color::Reset if truecolor => cell.fg = theme.dim,
            _ => cell.modifier.insert(Modifier::DIM),
        }
    }
}

const REASON_CHARS: usize = 96;

pub(crate) fn banner_spans(app: &App, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    match &app.state.link {
        Link::Connecting => spans.push(Span::styled(" connecting… ", theme.dim_style())),
        Link::Connected => {
            if let Some(route) = &app.state.route {
                spans.push(Span::styled(format!(" {route} "), theme.dim_style()));
            }
        }
        Link::Disconnected { reason } => {
            // Incident: a cut at 28 showed a refused ssh as `link exit status: 255: Contr`; ssh's
            // own sentence leads the reason and needs the room.
            let mut short: String = reason.chars().take(REASON_CHARS).collect();
            if reason.chars().nth(REASON_CHARS).is_some() {
                short.push('…');
            }
            spans.push(Span::styled(
                format!(" ✕ disconnected: {short} "),
                Style::default().fg(theme.error),
            ));
        }
    }
    if let Some(note) = &app.state.banner {
        spans.push(Span::styled(
            format!(" {note}"),
            Style::default().fg(theme.warning),
        ));
    }
    if app.state.dropped_frames > 0 {
        spans.push(Span::styled(
            format!("  dropped:{}", app.state.dropped_frames),
            theme.dim_style(),
        ));
    }
    if !spans.is_empty() && app.state.sidebar == SidebarMode::Hidden {
        let back = keys::hint_label(keys::Action::ToggleSidebar, app.cmd_hints);
        spans.push(Span::styled(format!("  {back}"), theme.dim_style()));
    }
    spans
}

/// Each hint is a keycap on a dock: the bodies are cell backgrounds so the chord stays real text,
/// and only the rounded ends, cells with no text in them, are images.
pub(crate) fn render_hint_buttons(app: &mut App, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    use keys::Action as A;
    let hues = [
        (A::Navigator, theme.accent),
        (A::NewSession, theme.success),
        (A::ToggleSidebar, theme.cyan),
        (A::ToggleNotebook, theme.orange),
        (A::ToggleDiff, theme.error),
        (A::Keys, theme.magenta),
    ];
    let width_of = |text: &str| Line::raw(text).width();
    let mut fit = usize::from(area.width);
    let items = loop {
        let items = keys::hint_items(false, app.cmd_hints, fit);
        let need: usize = items
            .iter()
            .map(|(text, _)| width_of(text) + 5)
            .sum::<usize>()
            + 1;
        if need <= usize::from(area.width) || fit == 0 {
            break items;
        }
        fit -= 1;
    };
    let dark = match theme.tier {
        ColorTier::TrueColor => Color::Rgb(0x1b, 0x1d, 0x2b),
        _ => Color::Black,
    };
    let base = theme
        .user_bg
        .map_or_else(Style::default, |dock| Style::default().bg(dock));
    let buffer = frame.buffer_mut();
    let mut put = |x: u16, text: &str, style: Style| {
        let room = usize::from(area.right().saturating_sub(x));
        buffer.set_stringn(x, area.y, text, room, style).0
    };
    let mut caps: Vec<(u16, Color, bool, Option<Color>)> = Vec::new();
    caps.extend(theme.user_bg.map(|dock| (area.x, dock, true, None)));
    let mut x = area.x.saturating_add(1);
    let mut buttons = Vec::new();
    let count = items.len();
    for (index, (text, action)) in items.into_iter().enumerate() {
        let (Some((chord, label)), Some(action)) = (text.split_once(' '), action) else {
            continue;
        };
        let width = u16::try_from(width_of(&text) + 4).unwrap_or(u16::MAX);
        let button = Rect::new(x, area.y, width, 1).intersection(area);
        let hovered = app
            .pointer
            .is_some_and(|(px, py)| button.contains((px, py).into()));
        let hue = hues
            .iter()
            .find(|(a, _)| *a == action)
            .map_or(theme.accent, |(_, c)| *c);
        let fill = if hovered { lighten(hue) } else { dimmer(hue) };
        x = put(x, " ", base);
        caps.push((x, fill, true, theme.user_bg));
        let key = Style::default()
            .fg(dark)
            .bg(fill)
            .add_modifier(Modifier::BOLD);
        x = put(x.saturating_add(1), chord, key);
        caps.push((x, fill, false, theme.user_bg));
        let text = if hovered { theme.muted } else { theme.dim };
        x = put(x.saturating_add(1), " ", base);
        x = put(x, label, base.fg(text));
        x = put(x, " ", base);
        if index + 1 < count {
            x = put(x, "│", base.fg(theme.dim));
        }
        buttons.push((button, action));
    }
    caps.extend(theme.user_bg.map(|dock| (x, dock, false, None)));
    let (cell_w, h) = cell_pixels();
    for (at, fill, left, under) in caps {
        let Some(cell) = buffer.cell_mut((at, area.y)) else {
            continue;
        };
        cell.set_symbol(" ");
        cell.set_bg(if app.kitty {
            under.unwrap_or(Color::Reset)
        } else {
            fill
        });
        if app.kitty
            && let Some(hits) = app.hits.as_mut()
        {
            hits.avatars.push(crate::avatar::Placement {
                col: at,
                row: area.y,
                cols: 1,
                rows: 1,
                key: format!("cap#{at}#{left}#{cell_w}x{h}#{fill:?}"),
                seed: String::new(),
                accent: rgb(fill),
                state: None,
                art: crate::avatar::Art::Cap {
                    width: cell_w,
                    height: h,
                    left,
                },
            });
        }
    }
    if let Some(hits) = app.hits.as_mut() {
        hits.hint_buttons = buttons;
    }
}

/// The glyph before a title: none for an idle session, whose open circle said nothing.
pub(crate) fn title_mark(status: crate::model::SessionStatus) -> String {
    match status {
        crate::model::SessionStatus::Idle => " ".to_owned(),
        other => format!(" {} ", other.glyph()),
    }
}

/// A name prints in over this long, whole, whatever its length: a cap on the sentence, not the word.
pub(crate) const NAME_REVEAL: std::time::Duration = std::time::Duration::from_millis(300);

/// The scheduler's step while a name prints: the console's ordinary animation tick.
pub(crate) const NAME_FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// A name that just arrived, cut to what it has printed by `elapsed`; `None` is a name already there.
pub(crate) fn name_shown(name: &str, elapsed: Option<std::time::Duration>) -> String {
    let Some(elapsed) = elapsed else {
        return name.to_owned();
    };
    let length = name.chars().count();
    if length == 0 {
        return String::new();
    }
    let length = u128::try_from(length).unwrap_or(u128::MAX);
    let step = (NAME_REVEAL.as_millis() / length).max(1);
    // The first character lands with the name, so the row never blanks a frame between the two.
    let shown = (1 + elapsed.as_millis() / step).min(length);
    name.chars()
        .take(usize::try_from(shown).unwrap_or(usize::MAX))
        .collect()
}

pub(crate) fn status_style(theme: &Theme, status: SessionStatus) -> Style {
    match status {
        SessionStatus::Blocked => Style::default().fg(theme.error),
        SessionStatus::Working => Style::default().fg(theme.warning),
        SessionStatus::DoneUnseen => Style::default()
            .fg(theme.success)
            .add_modifier(Modifier::BOLD),
        SessionStatus::Idle => theme.muted_style(),
        SessionStatus::Unknown => theme.dim_style(),
    }
}

/// A keycap at rest, three fifths of its colour: the hint row names keys, it should not shout.
fn dimmer(color: Color) -> Color {
    let down = |c: u8| u8::try_from(u16::from(c) * 3 / 5).unwrap_or(c);
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(down(r), down(g), down(b)),
        other => other,
    }
}

pub(crate) fn lighten(color: Color) -> Color {
    let (r, g, b) = rgb(color);
    let up = |c: u8| c.saturating_add((255 - c) / 4);
    match color {
        Color::Rgb(..) => Color::Rgb(up(r), up(g), up(b)),
        other => other,
    }
}

pub(crate) fn gear_height(sidebar_width: u16, kitty: bool) -> u16 {
    match (sidebar_width, kitty) {
        (0, _) => 0,
        (_, false) => 1,
        (_, true) => GEAR_ROWS,
    }
}

pub(crate) fn render_gear(app: &mut App, frame: &mut Frame<'_>, gear: Rect, theme: &Theme) {
    let key = keys::chord_for(keys::Action::Settings, app.cmd_hints);
    let key = Span::styled(key, theme.dim_style());
    let full = app.state.sidebar == SidebarMode::Full;
    if !app.kitty {
        let label = if full {
            format!(" {GEAR} settings ")
        } else {
            format!(" {GEAR} ")
        };
        let line = Line::from(vec![Span::styled(label, theme.muted_style()), key]);
        frame.render_widget(Paragraph::new(line), gear);
        return;
    }
    let col = gear.x.saturating_add(if full { 1 } else { 2 });
    let (cell_w, cell_h) = cell_pixels();
    let width = cell_w.saturating_mul(usize::from(GEAR_COLS)).clamp(8, 384);
    let height = cell_h.saturating_mul(usize::from(GEAR_ROWS)).clamp(8, 384);
    let accent = rgb(theme.muted);
    if let Some(hits) = app.hits.as_mut() {
        hits.avatars.push(crate::avatar::Placement {
            col,
            row: gear.y,
            cols: GEAR_COLS,
            rows: GEAR_ROWS,
            key: format!("settings-gear#{width}x{height}#{accent:?}"),
            seed: String::new(),
            accent,
            state: None,
            art: crate::avatar::Art::Gear { width, height },
        });
    }
    if full {
        let x = col.saturating_add(GEAR_COLS).saturating_add(1);
        let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let at = Rect::new(
            x,
            gear.y.saturating_add(1),
            gear.right().saturating_sub(x),
            1,
        );
        frame.render_widget(
            Paragraph::new(Line::styled("Settings", bold)),
            at.intersection(gear),
        );
    }
}

pub(crate) fn closer_image(hits: &mut Hits, pane: &PaneView, at: Rect, theme: &Theme) {
    let fill = rgb(if pane.focused { theme.muted } else { theme.dim });
    let (cell_w, cell_h) = cell_pixels();
    let (w, h) = (cell_w.saturating_mul(usize::from(at.width)), cell_h);
    hits.avatars.push(crate::avatar::Placement {
        col: at.x,
        row: at.y,
        cols: at.width,
        rows: 1,
        key: format!("closer#{}#{w}x{h}#{fill:?}", pane.id.raw()),
        seed: String::new(),
        accent: fill,
        state: None,
        art: crate::avatar::Art::Closer {
            width: w,
            height: h,
        },
    });
}

fn rgb(color: Color) -> (u8, u8, u8) {
    yi_tui::chrome::rgb(color, yi_tui::orb::kitty::INK_RGB)
}

/// 8×16 when the terminal does not report its pixel size.
pub(crate) fn cell_pixels() -> (usize, usize) {
    yi_tui::chrome::cell_pixels().unwrap_or((8, 16))
}

/// Border cells with edge-bit union, so shared pane edges resolve to real
/// junctions instead of doubled lines.
pub(crate) fn borders(app: &mut App, frame: &mut Frame<'_>, view: &ViewState, theme: &Theme) {
    #[derive(Default, Clone, Copy)]
    struct EdgeCell {
        up: bool,
        down: bool,
        left: bool,
        right: bool,
    }
    let mut raster: HashMap<(u16, u16), EdgeCell> = HashMap::new();
    if let Some(x) = view.rail_edge {
        let screen = frame.area();
        for y in screen.y..screen.bottom() {
            let cell = raster.entry((x, y)).or_default();
            (cell.up, cell.down) = (y > screen.y, true);
        }
    }
    for pane in &view.panes {
        let r = pane.rect;
        if r.width < 2 || r.height < 2 {
            continue;
        }
        let right = r.x.saturating_add(r.width).saturating_sub(1);
        let bottom = r.y.saturating_add(r.height).saturating_sub(1);
        for x in r.x..=right {
            let left_arm = x > r.x;
            let right_arm = x < right;
            for y in [r.y, bottom] {
                let cell = raster.entry((x, y)).or_default();
                cell.left |= left_arm;
                cell.right |= right_arm;
            }
        }
        for y in r.y..=bottom {
            let up_arm = y > r.y;
            let down_arm = y < bottom;
            for x in [r.x, right] {
                let cell = raster.entry((x, y)).or_default();
                cell.up |= up_arm;
                cell.down |= down_arm;
            }
        }
    }
    let buffer = frame.buffer_mut();
    for ((x, y), cell) in &raster {
        let symbol = glyph(cell.up, cell.down, cell.left, cell.right);
        if let Some(target) = buffer.cell_mut((*x, *y)) {
            target.set_symbol(symbol);
            target.set_style(theme.dim_style());
        }
    }
    let closable = app
        .state
        .tab()
        .is_some_and(|tab| tab.layout.pane_ids().len() > 1);
    for pane in &view.panes {
        let r = pane.rect;
        if r.width < 8 {
            continue;
        }
        let status = app
            .state
            .panes
            .get(&pane.id)
            .and_then(|p| p.session())
            .and_then(|s| app.state.sessions.get(s))
            .map(|row| row.status);
        let text = match status {
            Some(status) => format!("{}{} ", title_mark(status), pane.title),
            None => format!(" {} ", pane.title),
        };
        let mut right = r.right().saturating_sub(1);
        if closable {
            let width = 3;
            right = right.saturating_sub(width);
            let button = if app.kitty {
                Span::raw("   ")
            } else {
                Span::styled(" ✕ ", closer_style(pane, theme))
            };
            buffer.set_span(right, r.y, &button, width);
            if let Some(hits) = app.hits.as_mut() {
                hits.closers
                    .push((pane.id, Rect::new(right, r.y, width, 1)));
                if app.kitty {
                    closer_image(hits, pane, Rect::new(right, r.y, width, 1), theme);
                }
            }
        }
        let x = r.x.saturating_add(2);
        let max = right.saturating_sub(x).saturating_sub(1);
        let text: String = text.chars().take(usize::from(max)).collect();
        let chip = Style::default().fg(pane.hue);
        let style = if pane.focused {
            chip.add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else if matches!(theme.tier, ColorTier::Ansi16) {
            theme.dim_style()
        } else {
            chip
        };
        let span = Span::styled(text, style);
        let (end, _) = buffer.set_span(x, r.y, &span, max);
        if let Some(hits) = app.hits.as_mut() {
            hits.titles
                .push((pane.id, Rect::new(x, r.y, end.saturating_sub(x), 1)));
        }
    }
}

fn closer_style(pane: &PaneView, theme: &Theme) -> Style {
    if pane.focused {
        theme.muted_style()
    } else {
        theme.dim_style()
    }
}

pub(crate) fn thumbs(frame: &mut Frame<'_>, view: &ViewState, theme: &Theme) {
    let buffer = frame.buffer_mut();
    for pane in &view.panes {
        let Some((total, top)) = pane.scroll else {
            continue;
        };
        let track = usize::from(pane.rect.height).saturating_sub(2);
        if track == 0 || pane.rect.width < 2 || total <= track {
            continue;
        }
        let length = track
            .saturating_mul(track)
            .div_ceil(total)
            .max(1)
            .min(track);
        let travel = track.saturating_sub(length);
        let offset = travel
            .saturating_mul(top)
            .checked_div(total.saturating_sub(track))
            .unwrap_or(0)
            .min(travel);
        let style = if pane.focused {
            Style::default().fg(pane.hue)
        } else {
            theme.dim_style()
        };
        let x = pane
            .rect
            .x
            .saturating_add(pane.rect.width)
            .saturating_sub(1);
        for row in 0..length {
            let Ok(step) = u16::try_from(offset.saturating_add(row)) else {
                break;
            };
            let y = pane.rect.y.saturating_add(1).saturating_add(step);
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.set_symbol("┃");
                cell.set_style(style);
            }
        }
    }
}

fn glyph(up: bool, down: bool, left: bool, right: bool) -> &'static str {
    match (up, down, left, right) {
        (true, true, true, true) => "┼",
        (true, true, true, false) => "┤",
        (true, true, false, true) => "├",
        (true, true, false, false) | (true, false, false, false) | (false, true, false, false) => {
            "│"
        }
        (true, false, true, true) => "┴",
        (false, true, true, true) => "┬",
        (false, false, true, true) | (false, false, true, false) | (false, false, false, true) => {
            "─"
        }
        (true, false, true, false) => "╯",
        (true, false, false, true) => "╰",
        (false, true, true, false) => "╮",
        (false, true, false, true) => "╭",
        (false, false, false, false) => " ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Dies with a long title still printing at the cap, or a short one cut early: 300 ms is the
    /// whole sentence, so a title and its neighbour land together whatever their length.
    #[test]
    fn a_name_prints_in_whole_within_the_cap_at_any_length() {
        let long = "word ".repeat(10);
        for name in [
            "Hi".to_owned(),
            "name this chat".to_owned(),
            long.trim_end().to_owned(),
        ] {
            assert_eq!(
                name_shown(&name, Some(Duration::ZERO)),
                name.chars().take(1).collect::<String>(),
                "{name:?}"
            );
            assert_eq!(name_shown(&name, Some(NAME_REVEAL)), name);
            let half = name_shown(&name, Some(NAME_REVEAL / 2));
            assert!(!half.is_empty(), "{name:?} printed nothing at half");
            assert!(name.starts_with(&half), "{name:?} at half: {half:?}");
            if name.chars().count() > 4 {
                assert!(
                    half.chars().count() < name.chars().count(),
                    "{name:?} finished at half"
                );
            }
        }
        assert_eq!(name_shown("name this chat", None), "name this chat");
        assert_eq!(name_shown("", Some(Duration::ZERO)), "");
    }
}
