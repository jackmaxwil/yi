use std::fmt;
use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};
use ratatui::prelude::CrosstermBackend;
use ratatui::text::Line;

/// Test backend (§17.3; ratatui 0.29 keeps
/// `CrosstermBackend::writer` private, so the parser sits behind a shared
/// handle): wraps a CrosstermBackend over a vt100::Parser to mock a real
/// terminal without ever touching stdout — size and cursor position come
/// from the parser.
pub mod session {
    include!("session.rs");
}
pub use crate::tool_cell_support::flat;

/// A tool call's end as the runtime sends it: its text, its record and whether it failed.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn tool_ended(
    app: &mut yi_tui::app::App,
    (id, tool): (&str, &str),
    text: &str,
    is_error: bool,
    details: serde_json::Value,
) {
    app.reduce_agent(yi_types::event::AgentEvent::ToolExecutionEnd {
        tool_call_id: id.to_owned(),
        tool_name: tool.to_owned(),
        result: yi_types::event::ToolResult {
            content: vec![yi_types::message::Content::Text {
                text: text.to_owned(),
                text_signature: None,
            }],
            details,
            usage: None,
            added_tool_names: None,
            terminate: None,
        },
        is_error,
    });
}

pub fn flat_trimmed(lines: &[Line<'_>]) -> Vec<String> {
    flat(lines)
        .into_iter()
        .map(|row| row.trim_end().to_owned())
        .collect()
}

/// The rows that name a child in an agents table, each as its words: mark, name, state, what
/// it said, time. A frame's bars are dropped, so a lone row and a framed one read alike.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn agent_rows(rows: &[String]) -> Vec<Vec<String>> {
    const MARKS: [&str; 6] = ["●", "✕", "◐", "○", "?", "!"];
    let words = |row: &String| -> Vec<String> {
        let parts = row.split(|c: char| c.is_whitespace() || c == '│');
        parts.filter(|w| !w.is_empty()).map(str::to_owned).collect()
    };
    let named = |words: &Vec<String>| words.first().is_some_and(|m| MARKS.contains(&m.as_str()));
    rows.iter().map(words).filter(named).collect()
}

pub fn isolated(test: &str) -> Result<bool, Box<dyn std::error::Error>> {
    const CHILD: &str = "TUI_ISOLATED_TEST";
    if std::env::var(CHILD).is_ok_and(|name| name == test) {
        return Ok(false);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the catalog and trace sink need a fresh process for this test"
    )]
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !stdout.contains("test result: ok. 1 passed;") {
        return Err(format!(
            "isolated {test} failed: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(true)
}

use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct SharedParser(
    Arc<Mutex<vt100::Parser>>,
    Arc<Mutex<Vec<u8>>>,
    Arc<Mutex<Scrolled>>,
);

/// Incident: vt100 drops rows a scroll region scrolls off; kitty and Ghostty keep them if the
/// region starts at row 0. Logs them as those do; rows moved by a bare linefeed are not seen.
#[derive(Default)]
struct Scrolled {
    scan: Scan,
    region: Option<(u16, u16)>,
    rows: Vec<String>,
}

/// Crossterm writes one escape in several pieces, so the scan outlives a single write.
#[derive(Default)]
enum Scan {
    #[default]
    Ground,
    Esc,
    Csi(Vec<u8>),
}

impl Scrolled {
    /// Feeds one byte; returns how many top rows a scroll-up is about to push off the screen.
    fn step(&mut self, byte: u8, screen_rows: u16) -> Option<usize> {
        let mut off = None;
        self.scan = match (std::mem::take(&mut self.scan), byte) {
            (_, 0x1b) => Scan::Esc,
            (Scan::Esc, b'[') => Scan::Csi(Vec::new()),
            (Scan::Csi(mut params), 0x20..=0x3f) if params.len() < 32 => {
                params.push(byte);
                Scan::Csi(params)
            }
            (Scan::Csi(params), b'r') => {
                self.set_region(&params, screen_rows);
                Scan::Ground
            }
            (Scan::Csi(params), b'S') => {
                off = self.scroll_off(&params, screen_rows);
                Scan::Ground
            }
            _ => Scan::Ground,
        };
        off
    }

    fn numbers(params: &[u8]) -> Option<Vec<u16>> {
        params
            .iter()
            .all(|b| b.is_ascii_digit() || *b == b';')
            .then(|| {
                params
                    .split(|b| *b == b';')
                    .map(|part| {
                        std::str::from_utf8(part)
                            .ok()
                            .and_then(|text| text.parse().ok())
                            .unwrap_or(0)
                    })
                    .collect()
            })
    }

    /// vt100's own rule: a region needs top < bottom, anything else is the full screen.
    fn set_region(&mut self, params: &[u8], screen_rows: u16) {
        let Some(numbers) = Self::numbers(params) else {
            return;
        };
        let at = |i: usize, default: u16| match numbers.get(i) {
            Some(0) | None => default,
            Some(n) => *n,
        };
        let top = at(0, 1).saturating_sub(1);
        let bottom = at(1, screen_rows)
            .saturating_sub(1)
            .min(screen_rows.saturating_sub(1));
        self.region = (top < bottom).then_some((top, bottom));
    }

    fn scroll_off(&self, params: &[u8], screen_rows: u16) -> Option<usize> {
        let count = match Self::numbers(params)?.first() {
            Some(0) | None => 1,
            Some(n) => usize::from(*n),
        };
        let (top, bottom) = self.region.unwrap_or((0, screen_rows.saturating_sub(1)));
        (top == 0).then(|| count.min(usize::from(bottom) + 1))
    }
}

impl Write for SharedParser {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let (Ok(mut parser), Ok(mut scrolled)) = (self.0.lock(), self.2.lock()) {
            let mut fed = 0;
            for (at, byte) in buf.iter().enumerate() {
                let (rows, width) = parser.screen().size();
                if let Some(count) = scrolled.step(*byte, rows) {
                    parser.process(buf.get(fed..at).unwrap_or_default());
                    fed = at;
                    scrolled
                        .rows
                        .extend(parser.screen().rows(0, width).take(count));
                }
            }
            parser.process(buf.get(fed..).unwrap_or_default());
        }
        if let Ok(mut log) = self.1.lock() {
            log.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct VT100Backend {
    parser: SharedParser,
    crossterm_backend: CrosstermBackend<SharedParser>,
    /// Every link drawn so far as (URI, visible text): the emulator drops OSC 8.
    #[allow(dead_code, reason = "the shared harness serves several test binaries")]
    pub links: Vec<(String, String)>,
}

impl VT100Backend {
    #[allow(dead_code)]
    pub fn new(width: u16, height: u16) -> Self {
        Self::with_scrollback(width, height, 0)
    }

    pub fn with_scrollback(width: u16, height: u16, scrollback_len: usize) -> Self {
        ratatui::crossterm::style::force_color_output(true);
        let parser = SharedParser(
            Arc::new(Mutex::new(vt100::Parser::new(
                height,
                width,
                scrollback_len,
            ))),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Scrolled::default())),
        );
        Self {
            parser: parser.clone(),
            crossterm_backend: CrosstermBackend::new(parser),
            links: Vec::new(),
        }
    }

    pub fn contents(&self) -> String {
        self.parser
            .0
            .lock()
            .map(|parser| parser.screen().contents())
            .unwrap_or_default()
    }

    /// Simulate a terminal window resize: the emulator changes size under the
    /// running app, exactly as SIGWINCH does.
    #[allow(dead_code)]
    pub fn resize(&mut self, width: u16, height: u16) {
        if let Ok(mut parser) = self.parser.0.lock() {
            parser.set_size(height, width);
        }
        if let Ok(mut scrolled) = self.parser.2.lock() {
            scrolled.region = None;
        }
    }

    /// Every row that scrolled off the top, oldest first, then the visible screen.
    #[allow(dead_code)]
    pub fn transcript(&self) -> Vec<String> {
        let (Ok(parser), Ok(scrolled)) = (self.parser.0.lock(), self.parser.2.lock()) else {
            return Vec::new();
        };
        let width = parser.screen().size().1;
        let mut rows = scrolled.rows.clone();
        rows.extend(parser.screen().rows(0, width));
        rows
    }

    /// Drains the bytes written since the last call: what one frame actually
    /// sent the terminal, erases and all.
    #[allow(dead_code)]
    pub fn take_written(&mut self) -> String {
        let bytes = self
            .parser
            .1
            .lock()
            .map(|mut log| std::mem::take(&mut *log))
            .unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// The newest rows scrolled off the top, at most a screen's worth: vt100 underflows viewing
    /// deeper. It keeps only what a full-screen scroll pushed, not what a region scrolled off.
    #[allow(dead_code)]
    pub fn scrollback_tail(&self) -> Vec<String> {
        let Ok(mut parser) = self.parser.0.lock() else {
            return Vec::new();
        };
        let (height, width) = parser.screen().size();
        parser.set_scrollback(usize::from(height));
        let shown = parser.screen().scrollback();
        let rows = parser.screen().rows(0, width).take(shown).collect();
        parser.set_scrollback(0);
        rows
    }

    #[allow(dead_code)]
    pub fn row_text(&self, row: u16) -> String {
        self.parser
            .0
            .lock()
            .map(|parser| {
                let screen = parser.screen();
                let width = screen.size().1;
                // A cell no frame wrote shows blank on a real screen, so it reads as a space.
                (0..width)
                    .filter_map(|col| screen.cell(row, col))
                    .filter(|cell| !cell.is_wide_continuation())
                    .map(|cell| match cell.contents() {
                        text if text.is_empty() => " ".to_owned(),
                        text => text,
                    })
                    .collect::<String>()
            })
            .unwrap_or_default()
    }
    /// Whether the cell is drawn in reverse video, as a picked mark is.
    #[allow(dead_code, reason = "the shared harness serves several test binaries")]
    pub fn inverse(&self, row: u16, col: u16) -> bool {
        let parser = self.parser.0.lock().ok();
        parser.is_some_and(|parser| {
            parser
                .screen()
                .cell(row, col)
                .is_some_and(vt100::Cell::inverse)
        })
    }
    pub fn bgcolor(&self, row: u16, col: u16) -> Option<vt100::Color> {
        self.parser
            .0
            .lock()
            .ok()
            .and_then(|parser| parser.screen().cell(row, col).map(vt100::Cell::bgcolor))
    }

    fn cursor(&self) -> (u16, u16) {
        self.parser
            .0
            .lock()
            .map(|parser| parser.screen().cursor_position())
            .unwrap_or((0, 0))
    }

    fn screen_size(&self) -> (u16, u16) {
        self.parser
            .0
            .lock()
            .map(|parser| parser.screen().size())
            .unwrap_or((0, 0))
    }
}

impl Write for VT100Backend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.parser.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.parser.flush()
    }
}

impl fmt::Display for VT100Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.contents())
    }
}

impl Backend for VT100Backend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let links = &mut self.links;
        self.crossterm_backend.draw(content.inspect(|(_, _, cell)| {
            let Some((uri, glyph)) = yi_tui::links::wrapper(cell.symbol()) else {
                return;
            };
            match links.last_mut() {
                Some((held, shown)) if held == uri => shown.push_str(glyph),
                _ => links.push((uri.to_owned(), glyph.to_owned())),
            }
        }))
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.crossterm_backend.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.crossterm_backend.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        let (row, col) = self.cursor();
        Ok(Position::new(col, row))
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.crossterm_backend.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.crossterm_backend.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.crossterm_backend.clear_region(clear_type)
    }

    fn append_lines(&mut self, line_count: u16) -> io::Result<()> {
        self.crossterm_backend.append_lines(line_count)
    }

    fn size(&self) -> io::Result<Size> {
        let (rows, cols) = self.screen_size();
        Ok(Size::new(cols, rows))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        let (rows, cols) = self.screen_size();
        Ok(WindowSize {
            columns_rows: Size::new(cols, rows),
            pixels: Size {
                width: 640,
                height: 480,
            },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.parser.flush()
    }

    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, scroll_by: u16) -> io::Result<()> {
        self.crossterm_backend.scroll_region_up(region, scroll_by)
    }

    fn scroll_region_down(
        &mut self,
        region: std::ops::Range<u16>,
        scroll_by: u16,
    ) -> io::Result<()> {
        self.crossterm_backend.scroll_region_down(region, scroll_by)
    }
}

/// The row the composer's bottom border sits on, when it is the last row given: both corners
/// intact. Callers hand it the rows up to the pane's bottom, so the border is the pane's last.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn composer_bottom(rows: &[String]) -> Option<usize> {
    let at = rows.len().checked_sub(1)?;
    rows.get(at)
        .filter(|row| row.contains('╰') && row.contains('╯'))
        .map(|_| at)
}

/// A minimal catalog-free model for `TuiOptions`.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn test_model(id: &str) -> yi_types::model::Model {
    yi_types::model::Model {
        context_window: 128_000,
        max_tokens: 16_384,
        ..crate::fixture_model::model(id, "faux", "faux", "http://localhost:0", None)
    }
}

#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn options() -> yi_tui::app::TuiOptions {
    yi_tui::app::TuiOptions {
        model: test_model("faux-1"),
        session_name: "s".to_owned(),
        cwd: "/tmp".to_owned(),
        lane: None,
        context_window: 128_000,
        session_dir: String::new(),
        keys: Vec::new(),
        initial_prompt: None,
        pace: 0,
        follow: yi_types::config::FollowMode::default(),
        subagent_linger: std::time::Duration::from_secs(20),
        assist: None,
        start_notice: None,
    }
}

#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn app() -> yi_tui::app::App {
    yi_tui::app::App::new(
        options(),
        yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        80,
    )
}

pub fn child_host_options(
    dir: &crate::scratch::Scratch,
    max_children: usize,
    store: yi_runtime::goal::StoreHandle,
    factory: Arc<yi_runtime::subagent::ChildFactory>,
) -> yi_runtime::SubagentHostOptions {
    yi_runtime::SubagentHostOptions {
        own_name: "main".to_owned(),
        provider: Arc::new(yi_runtime::ProviderStream::new(None)),
        depth: 0,
        max_depth: 1,
        max_children,
        parent_session_dir: dir.to_path_buf(),
        cwd: dir.to_path_buf(),
        home: dir.join("home"),
        lane_slots: 1,
        defaults: Arc::new(|| (test_model("faux-1"), yi_types::model::Effort::Medium)),
        factory,
        notice: Arc::new(|_, _| {}),
        events: tokio::sync::broadcast::channel(64).0,
        parent_messages: Arc::new(Vec::new),
        report: Arc::new(|_, _| {}),
        attribute: Arc::new(|_| {}),
        store,
        plans_dir: dir.join(".yi/plans"),
        family_live: yi_runtime::fetch::KernelServiceMap::new(),
    }
}
/// Replay a recorded session as the event stream the reducer sees live: each
/// assistant entry re-streamed through `stream_with_deltas`, each tool result
/// paired with the call it answers, and every turn a typed prompt opens is
/// closed. The §10 scrub masks the ids the branch walk chains through, so
/// entries are ordered by the file's own `seq` instead.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn replay_stream(
    app: &mut yi_tui::app::App,
    path: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::Value;
    use std::collections::VecDeque;
    use yi_types::event::{AgentEvent, ToolResult};
    use yi_types::message::{AgentMessage, Attribution, Content};

    let text = std::fs::read_to_string(path)?;
    let entries = session::session_entries(&text)?;

    let mut calls: VecDeque<(String, Value)> = VecDeque::new();
    let mut turn_open = false;
    for message in entries {
        match &message {
            AgentMessage::User { .. } => {
                if message.attribution() == Attribution::User {
                    if turn_open {
                        app.reduce_agent(AgentEvent::AgentEnd {
                            messages: Vec::new(),
                            reason: None,
                        });
                    }
                    app.reduce_agent(AgentEvent::AgentStart);
                    turn_open = true;
                }
                app.reduce_agent(AgentEvent::MessageStart {
                    message: message.clone(),
                });
            }
            AgentMessage::Assistant {
                content,
                usage,
                response_id,
                ..
            } => {
                // The loop opens a turn per model reply; the answer it appends rides the last one.
                if !(usage.unknown && response_id.is_none()) {
                    app.reduce_agent(AgentEvent::TurnStart);
                }
                app.reduce_agent(AgentEvent::MessageStart {
                    message: message.clone(),
                });
                for event in yi_runtime::faux::stream_with_deltas(&message) {
                    app.reduce_agent(AgentEvent::MessageUpdate {
                        assistant_message_event: event,
                    });
                }
                app.reduce_agent(AgentEvent::MessageEnd {
                    message: message.clone(),
                });
                for block in content {
                    if let Content::ToolCall { id, arguments, .. } = block {
                        calls.push_back((id.clone(), Value::Object(arguments.clone())));
                    }
                }
            }
            AgentMessage::ToolResult {
                tool_call_id,
                tool_name,
                content,
                details,
                is_error,
                ..
            } => {
                let (id, args) = calls
                    .pop_front()
                    .unwrap_or_else(|| (tool_call_id.clone(), Value::Null));
                app.reduce_agent(AgentEvent::ToolExecutionStart {
                    tool_call_id: id.clone(),
                    tool_name: tool_name.clone(),
                    args,
                });
                app.reduce_agent(AgentEvent::ToolExecutionEnd {
                    tool_call_id: id,
                    tool_name: tool_name.clone(),
                    result: ToolResult {
                        content: content.clone(),
                        details: details.clone().unwrap_or(Value::Null),
                        usage: None,
                        added_tool_names: None,
                        terminate: None,
                    },
                    is_error: *is_error,
                });
            }
            AgentMessage::BashExecution { .. }
            | AgentMessage::Custom { .. }
            | AgentMessage::BranchSummary { .. }
            | AgentMessage::CompactionSummary { .. }
            | AgentMessage::Other(_) => {}
        }
    }
    if turn_open {
        app.reduce_agent(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        });
    }
    Ok(())
}

/// The live region as rows of a real screen.
pub fn live_rows(app: &mut yi_tui::app::App) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    rows_at(app, 24)
}

/// The live region as rows of a screen `height` rows tall, trailing blanks trimmed.
pub fn rows_at(
    app: &mut yi_tui::app::App,
    height: u16,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    rows_sized(app, 80, height)
}

const SETTLE_DRAWS: usize = 32;

pub fn rows_sized(
    app: &mut yi_tui::app::App,
    width: u16,
    height: u16,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    screen(app, None, (width, height)).map(|(rows, _)| rows)
}

type Screen = (Vec<String>, yi_tui::terminal::Terminal<VT100Backend>);

/// The settled frame of a `size` screen as its rows, and the terminal that drew it for the
/// styles a row's text does not carry. `port` is the session the frame reads its list from.
pub fn screen(
    app: &mut yi_tui::app::App,
    port: Option<&dyn yi_tui::port::SessionPort>,
    (width, height): (u16, u16),
) -> Result<Screen, Box<dyn std::error::Error>> {
    let mut terminal = yi_tui::terminal::Terminal::new(VT100Backend::new(width, height), 4)?;
    let mut rows = vec![String::new(); usize::from(height)];
    for _ in 0..SETTLE_DRAWS {
        yi_tui::render::draw(app, &mut terminal, port);
        let backend = terminal.backend();
        let now: Vec<String> = (0..height)
            .map(|row| backend.row_text(row).trim_end().to_owned())
            .collect();
        if now == rows {
            return Ok((rows, terminal));
        }
        rows = now;
    }
    if app.has_pending_commit() {
        return Err(
            format!("the paced queue never drained in {SETTLE_DRAWS} draws: {rows:#?}").into(),
        );
    }
    Ok((rows, terminal))
}

/// A session that holds a todo list and its claims and nothing else.
#[derive(Default)]
pub struct ListPort {
    pub todos: Option<yi_types::todo::TodoList>,
    pub claims: Option<Vec<yi_types::todo::Claim>>,
}

impl yi_tui::port::SessionPort for ListPort {
    fn history(&mut self) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn entries(&mut self) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn rewind(&mut self, _: &str) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn new_session(&mut self, _: &str, _: &str) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn undo(&mut self, _: &str) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn slash(&mut self, _: &str, _: &str, _: &str) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn select(
        &mut self,
        _: yi_types::model::Model,
        _: yi_types::model::Effort,
    ) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn plan(&mut self) -> yi_tui::port::Answer {
        yi_tui::port::Answer::Later
    }
    fn goal(&self) -> Option<yi_tui::hud::GoalView> {
        None
    }
    fn todo_list(&self) -> Option<yi_types::todo::TodoList> {
        self.todos.clone()
    }
    fn claims(&self, _: bool) -> Option<Vec<yi_types::todo::Claim>> {
        self.claims.clone()
    }
}

/// The longest assistant text a scrubbed real session holds, as a child's report would read.
pub fn recorded_answer() -> Result<String, Box<dyn std::error::Error>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sessions/01a0d6e4.jsonl"
    );
    let mut best = String::new();
    for line in std::fs::read_to_string(path)?.lines() {
        let entry: serde_json::Value = serde_json::from_str(line)?;
        for block in entry["message"]["content"].as_array().into_iter().flatten() {
            let text = block["text"].as_str().unwrap_or_default();
            if entry["message"]["role"] == "assistant" && text.len() > best.len() {
                best = text.to_owned();
            }
        }
    }
    Ok(best)
}
