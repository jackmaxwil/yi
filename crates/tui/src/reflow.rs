use std::time::{Duration, Instant};

/// Dragging a terminal edge rebuilds scrollback once, trailing, at the
/// settled width instead of at every intermediate one.
pub const REFLOW_DEBOUNCE: Duration = Duration::from_millis(75);

/// Per-terminal row caps for a rebuild (§17.3), mirroring documented scrollback
/// defaults: replaying more rows than the terminal retains is invisible work.
const VSCODE_MAX_ROWS: usize = 1_000;
const WINDOWS_TERMINAL_MAX_ROWS: usize = 9_001;
const WEZTERM_MAX_ROWS: usize = 3_500;
const ALACRITTY_MAX_ROWS: usize = 10_000;
const FALLBACK_MAX_ROWS: usize = 1_000;

/// A terminal-detection crate is not a §18.3 dependency Yi will take for four
/// constants, so the same two environment variables are read directly.
pub fn reflow_max_rows() -> usize {
    let program = std::env::var("TERM_PROGRAM").unwrap_or_default();
    let term = std::env::var("TERM").unwrap_or_default();
    if std::env::var_os("VSCODE_INJECTION").is_some() || program == "vscode" {
        return VSCODE_MAX_ROWS;
    }
    if std::env::var_os("WT_SESSION").is_some() {
        return WINDOWS_TERMINAL_MAX_ROWS;
    }
    if program == "WezTerm" {
        return WEZTERM_MAX_ROWS;
    }
    if program == "alacritty" || term.contains("alacritty") {
        return ALACRITTY_MAX_ROWS;
    }
    FALLBACK_MAX_ROWS
}

pub struct WidthChange {
    pub changed: bool,
    pub initialized: bool,
}

/// Observed width and rebuilt width are separate: a terminal can report an intermediate size
/// during a drag and settle after the rebuild, so the next draw must ask for one more.
#[derive(Debug, Default)]
pub struct ReflowState {
    last_observed_width: Option<u16>,
    last_reflow_width: Option<u16>,
    pending_reflow_width: Option<u16>,
    pending_until: Option<Instant>,
}

impl ReflowState {
    /// Record the width seen during a draw. The first initializes without scheduling: no
    /// old-width transcript exists yet, so treating it as a resize rebuilds for nothing.
    pub fn note_width(&mut self, width: u16) -> WidthChange {
        let previous = self.last_observed_width.replace(width);
        if previous.is_none() {
            self.last_reflow_width = Some(width);
        }
        WidthChange {
            changed: previous.is_some_and(|previous| previous != width),
            initialized: previous.is_none(),
        }
    }

    /// Against the width that rebuilt it, not the last one observed.
    pub fn reflow_needed_for_width(&self, width: u16) -> bool {
        self.last_reflow_width != Some(width) && self.pending_reflow_width != Some(width)
    }

    pub fn schedule_debounced(&mut self, target_width: Option<u16>, now: Instant) {
        if let Some(target_width) = target_width {
            self.pending_reflow_width = Some(target_width);
        }
        self.pending_until = Some(now + REFLOW_DEBOUNCE);
    }

    /// Run at the next opportunity, used after a stream consolidates: waiting out the
    /// debounce would leave terminal-wrapped stream rows in the finalized transcript.
    pub fn schedule_immediate(&mut self, now: Instant) {
        self.pending_reflow_width = None;
        self.pending_until = Some(now);
    }

    pub fn pending_until(&self) -> Option<Instant> {
        self.pending_until
    }

    pub fn pending_is_due(&self, now: Instant) -> bool {
        self.pending_until.is_some_and(|deadline| now >= deadline)
    }

    pub fn clear_pending_reflow(&mut self) {
        self.pending_until = None;
        self.pending_reflow_width = None;
    }

    /// "Seen during a draw" is not "repaired at this width".
    pub fn mark_reflowed_width(&mut self, width: u16) -> bool {
        self.last_reflow_width.replace(width) != Some(width)
    }
}

/// The transcript above the viewport belongs to a branch that no longer exists and sits in
/// scrollback no repaint reaches, so the scrollback goes and the viewport re-anchors.
pub(crate) fn clear_screen<B>(terminal: &mut crate::terminal::Terminal<B>)
where
    B: ratatui::backend::Backend + std::io::Write,
{
    // The screen itself is cleared through the backend so the headless screen
    // clears too; only the scrollback erase (`ESC[3J`) has no backend call.
    let _ = ratatui::backend::Backend::clear(terminal.backend_mut());
    let _ = terminal.backend_mut().write_all(b"\x1b[3J");
    let _ = ratatui::backend::Backend::set_cursor_position(
        terminal.backend_mut(),
        ratatui::layout::Position::ORIGIN,
    );
    let _ = std::io::Write::flush(terminal.backend_mut());
    let area = terminal.viewport_area();
    terminal.set_viewport_area(ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: area.width,
        height: area.height,
    });
    terminal.invalidate_viewport();
}

/// A width change invalidates every wrapped row in scrollback. Each event pushes the
/// deadline out, so a drag rebuilds once at the settled width.
pub(crate) fn schedule_reflow(app: &mut crate::app::App) {
    let width = u16::try_from(app.width).unwrap_or(u16::MAX);
    let change = app.reflow.note_width(width);
    if change.initialized {
        return;
    }
    if !change.changed && !app.reflow.reflow_needed_for_width(width) {
        return;
    }
    app.reflow
        .schedule_debounced(Some(width), std::time::Instant::now());
}

/// §17.3: clear scrollback and the visible screen, then re-emit the retained transcript at the
/// current width. Row-capped at render, so rows the terminal would not retain are not written.
pub(crate) fn run_reflow<B>(
    app: &mut crate::app::App,
    terminal: &mut crate::terminal::Terminal<B>,
    width: usize,
    theme: &crate::colors::Theme,
) where
    B: ratatui::backend::Backend + std::io::Write,
{
    let now = std::time::Instant::now();
    if !app.reflow.pending_is_due(now) {
        return;
    }
    app.reflow.clear_pending_reflow();
    let target = u16::try_from(app.width).unwrap_or(u16::MAX);
    app.reflow.mark_reflowed_width(target);
    if app.history.is_empty() {
        return;
    }
    let lines = app
        .history
        .replay(width, theme, app.mode(), reflow_max_rows());
    if terminal.clear_scrollback_and_visible_screen().is_err() {
        return;
    }
    // The mark went with the screen; the next tick has to place it again.
    app.mark_orb_stale();
    // Invariant: the next append measures its separator from what scrollback now ends with.
    (
        app.last_commit_rows,
        app.last_commit_blank,
        app.last_commit_rule,
    ) = app.history.last_rows(width, theme, app.mode());
    let _ = crate::term::commit_lines(terminal, lines);
    terminal.invalidate_viewport();
}
