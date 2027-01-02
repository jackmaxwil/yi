use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::{IsTerminal, Write};
use std::ops::Range;

use ratatui::backend::{ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Position, Size};
use ratatui::prelude::CrosstermBackend;
use ratatui::text::Line;

use crate::terminal::Terminal;

/// `/dev/tty` when stdout is captured, so `$(yi …)` still gets a screen.
pub fn terminal_writer() -> std::io::Result<Box<dyn Write + Send>> {
    if std::io::stdout().is_terminal() {
        Ok(Box::new(std::io::stdout()))
    } else {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        Ok(Box::new(tty))
    }
}

/// Incident: a panic message printed while the screen is raw is lost with the screen.
pub fn restore_on_panic(restore: fn()) {
    let said = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        said(info);
    }));
}

/// RAII terminal state. Every step `Drop` restores is applied here and restore failures
/// log rather than panic; the panic hook restores first so its message lands on a sane screen.
pub struct TerminalGuard;

impl TerminalGuard {
    pub fn new(writer: &mut impl Write) -> std::io::Result<Self> {
        enter_terminal(writer)?;
        Ok(Self)
    }
}

/// Raw mode plus the §17.3 flags without owning the restore: the external editor hands the
/// tty to a child and re-enters while the startup guard still owns restore-on-exit.
pub fn enter_terminal(writer: &mut impl Write) -> std::io::Result<()> {
    enable_raw_mode()?;
    execute!(writer, EnableBracketedPaste)?;
    // DISAMBIGUATE + REPORT_ALTERNATE_KEYS is the minimum for Shift+Enter
    // (design §17.3); REPORT_ALL_KEYS breaks paste on some terminals.
    let _ = execute!(
        writer,
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
        )
    );
    Ok(())
}

pub fn set_mouse_capture(writer: &mut impl Write, enabled: bool) {
    if enabled {
        let _ = execute!(writer, EnableMouseCapture);
    } else {
        let _ = execute!(writer, DisableMouseCapture);
    }
}

pub fn restore_terminal(writer: &mut impl Write) {
    let _ = execute!(writer, DisableMouseCapture);
    if let Err(error) = execute!(writer, PopKeyboardEnhancementFlags) {
        eprintln!("yi: failed to pop keyboard flags: {error}");
    }
    if let Err(error) = execute!(writer, DisableBracketedPaste) {
        eprintln!("yi: failed to disable bracketed paste: {error}");
    }
    if let Err(error) = disable_raw_mode() {
        eprintln!("yi: failed to disable raw mode: {error}");
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        restore_terminal(&mut out);
    }
}

pub type Backend = ControlPictures<CrosstermBackend<Squiggle<Box<dyn Write + Send>>>>;

/// OSC 2 with every control character dropped. Incident: a session named from its first prompt
/// held `BEL ESC]52;…`, which ended the title early and had the terminal write the clipboard.
pub fn window_title_osc(title: &str) -> String {
    let title: String = title.chars().filter(|c| !c.is_control()).collect();
    format!("\x1b]2;{title}\x07")
}

/// A control character as its Control Pictures glyph: U+2400 + c for C0, U+2421 for DEL,
/// and U+FFFD for a C1 control, which has no picture. Anything else is itself.
pub fn control_picture(c: char) -> char {
    match c {
        '\0'..='\u{1f}' => char::from_u32(0x2400 + u32::from(c)).unwrap_or('\u{fffd}'),
        '\u{7f}' => '\u{2421}',
        c if c.is_control() => '\u{fffd}',
        c => c,
    }
}

/// The real terminal's backend. Invariant: a control character in a cell reaches the terminal
/// as its glyph, one cell for one cell, so no body can move the cursor under ratatui's layout.
pub struct ControlPictures<B>(pub B);

impl<B: ratatui::backend::Backend> ratatui::backend::Backend for ControlPictures<B> {
    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let cells: Vec<(u16, u16, Cow<'a, Cell>)> = content
            .map(|(x, y, cell)| {
                // One glyph for the cell: ratatui gives the CRLF grapheme one cell, not two.
                let control = cell.symbol().chars().find(|c| c.is_control());
                let link = crate::links::target_of(cell);
                if control.is_none() && link.is_none() {
                    return (x, y, Cow::Borrowed(cell));
                }
                let mut shown = cell.clone();
                if let Some(control) = control {
                    shown.set_symbol(control_picture(control).encode_utf8(&mut [0; 4]));
                }
                // Invariant: the escape is written after the glyph is pictured, so no cell
                // text reaches the terminal as a control character.
                if let Some(uri) = link {
                    let linked = format!("\x1b]8;;{uri}\x07{}\x1b]8;;\x07", shown.symbol());
                    shown.set_symbol(&linked);
                    shown.underline_color = ratatui::style::Color::Reset;
                }
                (x, y, Cow::Owned(shown))
            })
            .collect();
        self.0
            .draw(cells.iter().map(|(x, y, cell)| (*x, *y, cell.as_ref())))
    }

    fn append_lines(&mut self, n: u16) -> std::io::Result<()> {
        self.0.append_lines(n)
    }

    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.0.hide_cursor()
    }

    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.0.show_cursor()
    }

    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        self.0.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        self.0.set_cursor_position(position)
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.0.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        self.0.clear_region(clear_type)
    }

    fn size(&self) -> std::io::Result<Size> {
        self.0.size()
    }

    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        self.0.window_size()
    }

    fn flush(&mut self) -> std::io::Result<()> {
        ratatui::backend::Backend::flush(&mut self.0)
    }

    fn scroll_region_up(&mut self, region: Range<u16>, count: u16) -> std::io::Result<()> {
        self.0.scroll_region_up(region, count)
    }

    fn scroll_region_down(&mut self, region: Range<u16>, count: u16) -> std::io::Result<()> {
        self.0.scroll_region_down(region, count)
    }
}

impl<B: Write> Write for ControlPictures<B> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// Inline viewport anchored at the cursor; the height follows the live
/// region from here on ([`crate::terminal::Terminal::resize_viewport`]).
pub fn build_terminal(
    writer: Box<dyn Write + Send>,
    height: u16,
    tier: crate::colors::ColorTier,
) -> std::io::Result<Terminal<Backend>> {
    Terminal::new(backend(writer, tier), height)
}

/// The writer as the screen draws to it, links on; apart from [`build_terminal`] because that
/// one asks a real terminal for its size.
pub fn backend(writer: Box<dyn Write + Send>, tier: crate::colors::ColorTier) -> Backend {
    crate::links::enable();
    ControlPictures(CrosstermBackend::new(Squiggle::new(writer, tier)))
}

/// The synchronized bracket lives on the whole frame ([`sync_frame`]), not here: bracketing
/// the commit alone presented a scrolled screen with the previous viewport under it.
pub fn commit_lines<B>(terminal: &mut Terminal<B>, lines: Vec<Line<'static>>) -> std::io::Result<()>
where
    B: ratatui::backend::Backend + Write,
{
    if lines.is_empty() {
        return Ok(());
    }
    let count = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    terminal.insert_before(count, |buf| {
        for (i, line) in lines.iter().enumerate() {
            let Ok(y) = u16::try_from(i) else { continue };
            buf.set_line(0, y, line, buf.area.width);
        }
    })?;
    Ok(())
}

/// One bracket around commit, viewport resize, reflow and draw, so the scroll and the new
/// viewport present together; a stale viewport under a scrolled screen flashes per paragraph.
pub fn sync_frame<B, R>(terminal: &mut Terminal<B>, frame: impl FnOnce(&mut Terminal<B>) -> R) -> R
where
    B: ratatui::backend::Backend + Write,
{
    let opened = execute!(terminal.backend_mut(), BeginSynchronizedUpdate).is_ok();
    let result = frame(terminal);
    if opened {
        let _ = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
    }
    result
}

/// Image work on a tick that drew no text still presents as one update, so a placement and the
/// delete of the image it replaced never show apart. Writes nothing when `write` wrote nothing.
pub fn framed(out: &mut impl Write, write: impl FnOnce(&mut Vec<u8>)) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    write(&mut bytes);
    if bytes.is_empty() {
        return Ok(());
    }
    out.write_all(b"\x1b[?2026h")?;
    out.write_all(&bytes)?;
    out.write_all(b"\x1b[?2026l")?;
    out.flush()
}

/// Incident: SGR 4 in the error color painted the whole word red. A `58` underline color is
/// preceded by SGR 4:3 here, so the letters keep their color and the mark is a curl.
pub struct Squiggle<W> {
    inner: W,
    held: Vec<u8>,
    curly: bool,
}

impl<W> Squiggle<W> {
    /// Below the true-color tier, which carries SGR 58, the `58`/`59` underline colors are
    /// dropped and the mark is a plain underline: such a terminal can read `58;5;1` as blink.
    pub fn new(inner: W, tier: crate::colors::ColorTier) -> Self {
        Self {
            inner,
            held: Vec::new(),
            curly: tier == crate::colors::ColorTier::TrueColor,
        }
    }
}

/// Writes every complete sequence of `data` and returns how much it consumed; a sequence cut at
/// the end waits for the next write.
fn curl(inner: &mut impl Write, data: &[u8], curly: bool) -> std::io::Result<usize> {
    let mut at = 0;
    while let Some(offset) = data
        .get(at..)
        .and_then(|rest| rest.iter().position(|b| *b == 0x1b))
    {
        let start = at.saturating_add(offset);
        inner.write_all(data.get(at..start).unwrap_or_default())?;
        let Some(end) = csi_end(data, start) else {
            return Ok(start);
        };
        let seq = data.get(start..end).unwrap_or_default();
        let colored = is_underline_color(seq) || seq == b"\x1b[59m";
        if curly && is_underline_color(seq) {
            inner.write_all(b"\x1b[4:3m")?;
        }
        if curly || !colored {
            inner.write_all(seq)?;
        }
        at = end;
    }
    inner.write_all(data.get(at..).unwrap_or_default())?;
    Ok(data.len())
}

fn csi_end(data: &[u8], start: usize) -> Option<usize> {
    if data.get(start.saturating_add(1))? != &b'[' {
        return Some(start.saturating_add(1));
    }
    let mut j = start.saturating_add(2);
    while data.get(j).is_some_and(|byte| *byte < 0x40) {
        j = j.saturating_add(1);
    }
    data.get(j)?;
    Some(j.saturating_add(1))
}

fn is_underline_color(seq: &[u8]) -> bool {
    seq.last() == Some(&b'm')
        && seq.get(2..4) == Some(b"58".as_slice())
        && (seq.len() == 5 || seq.get(4) == Some(&b';'))
}

impl<W: Write> Write for Squiggle<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.held.is_empty() {
            let used = curl(&mut self.inner, buf, self.curly)?;
            self.held
                .extend_from_slice(buf.get(used..).unwrap_or_default());
        } else {
            self.held.extend_from_slice(buf);
            let used = curl(&mut self.inner, &self.held, self.curly)?;
            self.held.drain(..used);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.write_all(&self.held)?;
        self.held.clear();
        self.inner.flush()
    }
}
