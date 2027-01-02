#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

//! `yi console` — the multi-agent workspace shell: an ACP client over the
//! `yi serve` daemon socket; the daemon owns every session, this renders.

pub mod app;
pub mod avatar;
pub mod browser;
mod chrome;
pub mod client;
mod code;
pub mod commit;
pub mod debugger;
#[cfg(test)]
#[path = "../../types/tests/support/dice.rs"]
mod dice;
mod draft;
mod editor_model;
mod editor_view;
pub mod files;
mod header;
mod hit;
pub mod keys;
pub mod kitty;
pub mod layout;
pub mod menu;
pub mod model;
mod names;
pub mod notify;
pub mod palette;
pub mod panes;
mod past_view;
pub mod placed;
mod primes;
pub mod pty;
pub mod records;
pub mod render;
pub mod search_view;
pub mod select;
pub mod settings;
mod settle;
pub mod sidebar;
pub mod sound;
mod start;
mod steps;
pub mod tests_view;
mod title;

use std::io::Stdout;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, Event as CtEvent};
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::crossterm::{ExecutableCommand, execute};
use yi_tui::capture::RecordingBackend;
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::drive::{
    Control, Deadline, Step, WaitPoll, keep_frame, key_event, poll_condition, typed_events,
};
use yi_tui::stop::{Stop, join_within};
use yi_tui::term::{ControlPictures, Squiggle};

use crate::app::{App, MouseKind};
use crate::client::{ClientEvent, Outbound};
use crate::layout::PaneId;
use crate::model::{Link, SessionStatus};

pub use title::{TitleOptions, UnknownScene};
use title::{title_playing, title_tick, title_wake, window_title};

pub struct ConsoleOptions {
    pub link: client::Dial,
    pub version: String,
    /// The command that updates the daemon's machine, for a refusal that names it.
    pub update_daemon: String,
    pub root: String,
    pub autostart: bool,
    pub auto_side: bool,
    pub auto_watch: bool,
    pub sound: bool,
    pub title: Option<TitleOptions>,
    pub open_apps: Vec<String>,
    pub sidebar: crate::model::SidebarMode,
    pub project_order: Vec<String>,
    pub pace: u16,
    pub follow: yi_types::config::FollowMode,
    pub subagent_linger: std::time::Duration,
    pub browser: Option<PathBuf>,
    pub engine: yi_types::config::BrowserEngine,
    pub chrome_pin: Option<crate::browser::Pinned>,
    pub home: Option<String>,
    pub remote: Option<crate::model::RemoteHome>,
    pub theme: Option<yi_types::config::ThemeConfig>,
    pub assist: Option<(yi_tui::assist::AssistSettings, PathBuf)>,
    pub mode: Option<String>,
    pub ensure_daemon: Option<client::RespawnDaemon>,
    pub restart: Option<Restart>,
}

/// Asked at each connect: `Some(Ok)` when this console's own installed file was replaced by
/// one that starts, so it quits to run it, `Some(Err)` says why not; false only asks whether.
pub type Restart = std::sync::Arc<dyn Fn(bool) -> Option<Result<(), String>> + Send + Sync>;

const RESTART_WAITS: &str =
    "yi was updated; this console restarts once its shells and browser panes are closed";

/// Invariant: asked once per connect, so a console restarts only with its server back to resume
/// its panes on; a reconnect inside one drain still counts.
fn restart_due(app: &mut App, connected: bool, restart: Option<&Restart>) -> bool {
    match restart.filter(|_| connected).and_then(|check| check(true)) {
        Some(Ok(())) => true,
        Some(Err(why)) => {
            app.note(&why);
            false
        }
        None => false,
    }
}

pub struct DriveOptions {
    pub script: Vec<ConsoleStep>,
    pub frames_dir: Option<PathBuf>,
    pub record: Option<PathBuf>,
    /// Wall clock the whole script gets; a paced console scene outlives the 60 s an assertion
    /// run needs.
    pub deadline_secs: u64,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone)]
pub enum ConsoleStep {
    Tui(Step),
    Mouse(MouseKind, u16, u16),
    Cmd(yi_tui::keymap::SingleKey),
    Paste(String),
    /// The window going to the front or leaving it, as a terminal reports it.
    Window(CtEvent),
}

/// What a terminal sends for `step`; `None` for one that types nothing or many keys.
pub fn input_event(step: &ConsoleStep) -> Option<CtEvent> {
    Some(match step {
        ConsoleStep::Mouse(kind, x, y) => CtEvent::Mouse(mouse_event(*kind, *x, *y)),
        ConsoleStep::Tui(Step::Key(key)) => CtEvent::Key(key_event(key)),
        ConsoleStep::Cmd(key) => {
            let mut event = key_event(key);
            event.modifiers |= ratatui::crossterm::event::KeyModifiers::SUPER;
            CtEvent::Key(event)
        }
        ConsoleStep::Paste(text) => CtEvent::Paste(text.clone()),
        ConsoleStep::Window(event) => event.clone(),
        ConsoleStep::Tui(_) => return None,
    })
}

/// The drive harness speaks crossterm, so a script runs the same button mapping a terminal does.
fn mouse_event(kind: MouseKind, column: u16, row: u16) -> ratatui::crossterm::event::MouseEvent {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    let kind = match kind {
        MouseKind::Down => MouseEventKind::Down(MouseButton::Left),
        MouseKind::RightDown => MouseEventKind::Down(MouseButton::Right),
        MouseKind::Moved => MouseEventKind::Moved,
        MouseKind::Up => MouseEventKind::Up(MouseButton::Left),
        MouseKind::Drag => MouseEventKind::Drag(MouseButton::Left),
        MouseKind::ScrollUp => MouseEventKind::ScrollUp,
        MouseKind::ScrollDown => MouseEventKind::ScrollDown,
    };
    ratatui::crossterm::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
    }
}

pub fn parse_script(source: &str) -> Result<Vec<ConsoleStep>, String> {
    let mut steps = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let error = |message: String| format!("line {}: {message}", index.saturating_add(1));
        if let Some(rest) = line.strip_prefix("mouse ") {
            let mut parts = rest.split_whitespace();
            let kind = match parts.next() {
                Some("down") => MouseKind::Down,
                Some("right") => MouseKind::RightDown,
                Some("move") => MouseKind::Moved,
                Some("up") => MouseKind::Up,
                Some("drag") => MouseKind::Drag,
                Some("scrollup") => MouseKind::ScrollUp,
                Some("scrolldown") => MouseKind::ScrollDown,
                other => return Err(error(format!("unknown mouse kind: {other:?}"))),
            };
            let x = parts
                .next()
                .and_then(|value| value.parse::<u16>().ok())
                .ok_or_else(|| error("mouse needs <kind> <x> <y>".to_owned()))?;
            let y = parts
                .next()
                .and_then(|value| value.parse::<u16>().ok())
                .ok_or_else(|| error("mouse needs <kind> <x> <y>".to_owned()))?;
            steps.push(ConsoleStep::Mouse(kind, x, y));
            continue;
        }
        if let Some(rest) = line.strip_prefix("cmd-") {
            let parsed = yi_tui::drive::parse_script(&format!("key {rest}")).map_err(error)?;
            let Some(Step::Key(key)) = parsed.into_iter().next() else {
                return Err(error(format!("cmd needs a key, got {rest:?}")));
            };
            steps.push(ConsoleStep::Cmd(key));
            continue;
        }
        if let Some(rest) = line.strip_prefix("paste ") {
            steps.push(ConsoleStep::Paste(rest.to_owned()));
            continue;
        }
        if let Some(rest) = line.strip_prefix("window ") {
            steps.push(ConsoleStep::Window(match rest.trim() {
                "front" => CtEvent::FocusGained,
                "away" => CtEvent::FocusLost,
                other => return Err(error(format!("window is front or away, got {other:?}"))),
            }));
            continue;
        }
        let parsed = yi_tui::drive::parse_script(line).map_err(error)?;
        if parsed
            .iter()
            .any(|step| matches!(step, Step::Hold(..) | Step::Release))
        {
            return Err(error(
                "hold and release need the solo drive: the console's model lives in the daemon"
                    .to_owned(),
            ));
        }
        steps.extend(parsed.into_iter().map(ConsoleStep::Tui));
    }
    yi_tui::drive::refuse_repeated_snaps(steps.iter().filter_map(|step| match step {
        ConsoleStep::Tui(step) => Some(step),
        ConsoleStep::Mouse(..)
        | ConsoleStep::Cmd(_)
        | ConsoleStep::Paste(_)
        | ConsoleStep::Window(_) => None,
    }))?;
    Ok(steps)
}

fn timing_step(
    app: &mut App,
    outbound: &Outbound,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
    step: &Step,
    started: Instant,
) -> Option<WaitPoll> {
    Some(match step {
        Step::Tick(ms) => {
            if app.clock == yi_tui::motion::Clock::Real {
                app.clock = yi_tui::motion::Clock::Fixed(Instant::now());
            }
            tick(app, outbound, events, *ms);
            WaitPoll::Done
        }
        Step::WaitIdle(ms) => poll_condition(!drive_idle(app), started, *ms, "wait-idle"),
        Step::Hold(..) | Step::Release => WaitPoll::Failed(
            "hold and release need the solo drive: the console's model lives in the daemon"
                .to_owned(),
        ),
        _ => return None,
    })
}

/// Moves the console's frozen clock a frame at a time, its chat panes with it.
fn tick(
    app: &mut App,
    outbound: &Outbound,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
    ms: u64,
) {
    let mut left = ms;
    while left > 0 {
        let step = left.min(yi_tui::drive::TICK_STEP_MS);
        app.clock.advance(Duration::from_millis(step));
        drain(app, outbound, events);
        left -= step;
    }
}

/// The idle tick: request deadlines, the list poll and animations advance at least this often.
const IDLE_POLL: Duration = Duration::from_millis(50);
/// Time for a busy daemon to read what was queued before the quit; a stuck one reads nothing.
const LEAVE: Duration = Duration::from_secs(2);

/// Whether a connect was among the events.
fn drain(
    app: &mut App,
    outbound: &Outbound,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
) -> bool {
    let mut span = yi_types::trace::span("console.drain");
    let (mut count, mut connected) = (0_u64, false);
    while let Ok(event) = events.try_recv() {
        count = count.saturating_add(1);
        connected |= matches!(event, ClientEvent::Connected);
        app.reduce_client(outbound, event);
    }
    span.set("events", count);
    let _tick = yi_types::trace::span("console.tick");
    app.tick(outbound);
    app.settle_theme_preview();
    title_tick(app);
    connected
}

fn draw<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    theme: &Theme,
) -> std::io::Result<()> {
    if !app.dirty {
        return Ok(());
    }
    app.dirty = false;
    if std::mem::take(&mut app.pending_clear) {
        terminal.clear()?;
        app.notebook_image.clear();
        app.state.browser_placed.clear();
    }
    let mut traced = yi_types::trace::frame();
    let _span = yi_types::trace::span("console.draw");
    let scroll = |app: &App| {
        let drag = app.selection.as_ref()?;
        Some(app.state.panes.get(&drag.pane)?.scroll_from_bottom)
    };
    let drawn = terminal.draw(|frame| {
        let computing = yi_types::trace::span("console.compute_view");
        let pinned = scroll(app);
        let mut view = render::compute_view(app, frame.area(), theme);
        drop(computing);
        let _rendering = yi_types::trace::span("console.render");
        let before = scroll(app);
        render::render(app, frame, &mut view, theme);
        app.selected.clear();
        if let Some(mut drag) = app.selection.take() {
            drag.follow(pinned, before, scroll(app));
            app.selected = crate::select::selected(
                app,
                &view,
                frame.buffer_mut(),
                &mut drag,
                theme.selection_bg(),
            );
            app.selection = Some(drag);
        }
        if let Some(cursor) = view.editor_cursor {
            frame.set_cursor_position(cursor);
        }
    })?;
    traced.work(yi_types::trace::Work::LaidOut, u64::from(drawn.area.height));
    Ok(())
}

pub fn run_console(options: &ConsoleOptions, control: Option<Control>, stop: &Stop) -> i32 {
    let theme = yi_tui::theme_file::startup(options.theme.as_ref());
    let setup = yi_types::trace::span("console.setup");
    yi_tui::highlight::prewarm();
    let (event_tx, events) = client::events();
    let (outbound, threads) = client::spawn_restarting(
        options.link.clone(),
        event_tx.clone(),
        options.ensure_daemon.clone(),
    );
    let mut app = App::new(options.root.clone(), theme);
    app.wake = Some(event_tx.clone());
    app.kitty = yi_tui::orb::kitty::supported();
    configure(&mut app, options);
    app.animate = true;
    app.osc_flavor = crate::notify::detect_flavor(
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var("KITTY_WINDOW_ID").ok().as_deref(),
    );
    app.cmd_hints = yi_tui::orb::kitty::kitty_named_terminal(
        std::env::var("TERM").ok().as_deref(),
        std::env::var("TERM_PROGRAM").ok().as_deref(),
    );
    if let Err(error) = enable_raw_mode() {
        eprintln!("error: raw mode: {error}");
        return 1;
    }
    yi_tui::term::restore_on_panic(restore_terminal);
    stop.attend(restore_terminal);
    let mut stdout = std::io::stdout();
    let _ = execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        ratatui::crossterm::event::EnableMouseCapture,
        ratatui::crossterm::event::EnableFocusChange
    );
    let _ = execute!(
        stdout,
        ratatui::crossterm::event::PushKeyboardEnhancementFlags(
            ratatui::crossterm::event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | ratatui::crossterm::event::KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
        )
    );
    let backend = ControlPictures(CrosstermBackend::new(Squiggle::new(stdout, theme.tier)));
    let mut terminal = match Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            restore_terminal();
            eprintln!("error: terminal: {error}");
            return 1;
        }
    };

    let stop_input = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let input = client::spawn_input(event_tx, std::sync::Arc::clone(&stop_input));
    drop(setup);
    let restart = options.restart.as_ref();
    let code = run_interactive(
        &mut app,
        &mut terminal,
        &events,
        &outbound,
        control,
        restart,
        stop,
    );
    stop_input.store(true, std::sync::atomic::Ordering::SeqCst);
    restore_terminal();
    join_all([input]);
    let kept = app.kept_line();
    teardown(&mut app, &outbound, events, threads);
    if let Some(kept) = kept {
        println!("{kept}");
    }
    code
}

fn run_interactive(
    app: &mut App,
    terminal: &mut Terminal<ControlPictures<CrosstermBackend<Squiggle<Stdout>>>>,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
    outbound: &Outbound,
    mut control: Option<Control>,
    restart: Option<&Restart>,
    stop: &Stop,
) -> i32 {
    let mut orb_owners = std::collections::HashMap::new();
    let mut scheduler = yi_tui::frame::FrameScheduler::default();
    let (mut connected, mut fresh) = (false, false);
    while !app.state.quit {
        if let Some(code) = stop.screen_over() {
            return code;
        }
        fresh |= drain(app, outbound, events);
        connected |= fresh;
        // Invariant: a restart drops what is typed, so it waits for the host to keep it; a shell
        // and a page are this process's own, and no host keeps them.
        let held = app.holds_restart();
        if std::mem::take(&mut fresh) && held && restart.is_some_and(|check| check(false).is_some())
        {
            // The transcript is drawn again at a connect, which takes a row in it away.
            app.state.banner = Some(RESTART_WAITS.to_owned());
            app.dirty = true;
        }
        let safe = connected && !held && !app.owes_drafts();
        if safe && restart_due(app, std::mem::take(&mut connected), restart) {
            return 0;
        }
        if app.dirty {
            scheduler.request();
        }
        let wake = scheduler
            .poll_timeout(Instant::now())
            .min(IDLE_POLL)
            .min(chat_wake(app))
            .min(app.avatars.wake().unwrap_or(IDLE_POLL))
            .min(title_wake(app).unwrap_or(IDLE_POLL))
            .min(app.state.name_wake(app.clock.now()).unwrap_or(IDLE_POLL))
            .min(
                control
                    .as_ref()
                    .map_or(IDLE_POLL, |_| yi_tui::drive::CONTROL_POLL),
            );
        // Incident: a 50 ms input poll delayed every daemon frame; any event now wakes the loop.
        match events.recv_timeout(wake) {
            Ok(ClientEvent::InputClosed(error)) => {
                let over = stop.screen_over();
                if over.is_none() {
                    eprintln!("error: input: {error}");
                }
                return over.unwrap_or(1);
            }
            Ok(event) => {
                fresh |= matches!(event, ClientEvent::Connected);
                app.reduce_client(outbound, event);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return 1,
        }
        fresh |= drain(app, outbound, events);
        if yi_tui::drive::serve(&mut control, |step, at| {
            timing_step(app, outbound, events, step, at)
        }) {
            app.dirty = true;
        }
        if app.dirty {
            scheduler.request();
        }
        let mut out = std::io::stdout();
        app.flush_osc(&mut out);
        let owners = &mut orb_owners;
        if step_frame(app, terminal, &mut scheduler, owners, &mut out, sound::ping).is_err() {
            return stop.screen_over().unwrap_or(1);
        }
    }
    0
}

/// Incident: with no text to draw the orb and avatars stopped advancing, so an orb froze
/// mid-morph once a turn ended; that step still moves them, in an update of their own.
fn step_frame<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    scheduler: &mut yi_tui::frame::FrameScheduler,
    orb_owners: &mut crate::app::ids::Owners,
    out: &mut impl std::io::Write,
    chime: impl FnOnce(),
) -> std::io::Result<()> {
    if std::mem::take(&mut app.chime.due) {
        chime();
    }
    if scheduler.should_draw(Instant::now()) {
        let start = Instant::now();
        let theme = app.theme;
        present(app, terminal, &theme, orb_owners, out)?;
        set_window_title(app);
        app.flush_osc(out);
        scheduler.mark_drawn(start, Instant::now());
    } else if app.kitty {
        let _ = yi_tui::term::framed(out, |out| {
            crate::app::ids::lease(app, orb_owners, out);
            place_chat_orbs(app, out);
            app.avatars.animate(out);
        });
    }
    Ok(())
}

/// Incident: images placed after the update closed sat on their old rows over moved text, so
/// the text and every image the frame moves land in one synchronized update.
fn present<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    theme: &Theme,
    orb_owners: &mut crate::app::ids::Owners,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let _ = out.execute(ratatui::crossterm::terminal::BeginSynchronizedUpdate);
    if app.kitty {
        crate::app::ids::lease(app, orb_owners, out);
    }
    let drawn = draw(app, terminal, theme);
    if app.kitty {
        place_avatars(app, out);
        place_notebook_image(app, out);
        crate::browser::place(app, out);
        place_chat_orbs(app, out);
        app.avatars.animate(out);
    }
    let _ = out.execute(ratatui::crossterm::terminal::EndSynchronizedUpdate);
    drawn
}

fn set_window_title(app: &mut App) {
    let title = window_title(app);
    if title != app.window_title {
        app.osc_out.push(yi_tui::term::window_title_osc(&title));
        app.window_title = title;
    }
}

/// The identicon over every rail row on screen; rows that scrolled off are deleted.
fn place_avatars(app: &mut App, out: &mut impl std::io::Write) {
    let rows: Vec<crate::avatar::Placement> = app
        .hits
        .as_ref()
        .filter(|_| !title_playing(app))
        .map(|hits| crate::avatar::uncovered(hits.avatars.clone(), &hits.overlays))
        .unwrap_or_default();
    app.avatars.sync(out, &rows);
}

fn in_sight(app: &App, id: PaneId) -> bool {
    app.hits.as_ref().is_some_and(|hits| {
        hits.rect_of(id)
            .is_some_and(|rect| !hits.overlays.iter().any(|cover| cover.intersects(rect)))
    })
}

/// Incident: the reveal's clock was missing here, so a streaming chat stepped only when the orb
/// or the idle poll woke the loop and drew at 28 fps in 2-row lurches.
fn chat_wake(app: &App) -> Duration {
    use crate::model::PaneContent;
    let focused = app.state.focused_pane_id();
    app.state
        .panes
        .iter()
        .filter_map(|(id, pane)| match &pane.content {
            PaneContent::Session {
                chat: Some(chat), ..
            } => {
                let shown = (app.hits.as_ref()).is_none_or(|hits| hits.rect_of(*id).is_some());
                let moves = Some(*id) == focused && chat.app.orb_animating();
                let orb = (moves && in_sight(app, *id)).then(|| chat.orb.wake());
                let reveal = shown.then(|| chat.app.reveal_wake());
                let wake = (chat.app.suggest_wake().min(chat.app.assist_wake()))
                    .min(chat.app.recap_wake())
                    .min(chat.app.expiry_wake());
                Some(
                    wake.min(reveal.unwrap_or(Duration::MAX))
                        .min(orb.unwrap_or(Duration::MAX)),
                )
            }
            _ => None,
        })
        .min()
        .unwrap_or(IDLE_POLL)
        .min(if title_playing(app) {
            yi_tui::title::FRAME
        } else {
            Duration::MAX
        })
}

/// One orb per drawn chat pane on its own image ids; only the focused pane animates, the rest
/// hold one placed frame. Incident: a closed or switched pane kept its orb.
fn place_chat_orbs(app: &mut App, out: &mut impl std::io::Write) {
    use crate::model::PaneContent;
    let focused = app.state.focused_pane_id();
    let shown: Vec<PaneId> = app
        .state
        .panes
        .keys()
        .copied()
        .filter(|id| in_sight(app, *id))
        .collect();
    for (id, pane) in &mut app.state.panes {
        let PaneContent::Session {
            chat: Some(chat), ..
        } = &mut pane.content
        else {
            continue;
        };
        if shown.contains(id) {
            yi_tui::orb::tick(&mut chat.app, out, &mut chat.orb, Some(*id) == focused);
            yi_tui::picture::tick(&mut chat.app, out);
            yi_tui::question::tick(&chat.app, out, &mut chat.card);
        } else {
            chat.orb.hide(out);
        }
        if shown.contains(id) && Some(*id) == focused {
            yi_tui::logos::tick(&chat.app, out, &mut chat.logos);
        } else {
            yi_tui::logos::delete_all(out, &mut chat.logos);
            yi_tui::question::hide(out, &mut chat.card);
        }
    }
}

/// The top half of a notebook pane's body, when it is big enough and nothing covers it.
pub(crate) fn notebook_half(app: &App, pane: PaneId) -> Option<ratatui::layout::Rect> {
    let rect = app.hits.as_ref()?.rect_of(pane)?;
    let inner = rect.inner(crate::layout::pane_margin(true, false));
    let half = ratatui::layout::Rect {
        height: inner.height / 2,
        ..inner
    };
    let covered = app.hits.as_ref().is_some_and(|hits| hits.covered(half));
    (half.height >= 3 && half.width >= 8 && !covered).then_some(half)
}

/// The focused notebook's newest picture over the pane's top half: a kernel plot, or an html or
/// svg display drawn by the page engine; other terminals keep the text placeholders.
fn place_notebook_image(app: &mut App, out: &mut impl std::io::Write) {
    use crate::model::PaneContent;
    let playing = title_playing(app);
    let focused = app.state.focused_pane_id().filter(|_| !playing);
    let newest = focused
        .and_then(|pane_id| app.state.panes.get(&pane_id))
        .and_then(|pane| {
            let PaneContent::Notebook { session, .. } = &pane.content else {
                return None;
            };
            let cells = session
                .as_ref()
                .map(|session| crate::panes::notebook_cells(&app.state.notebooks, session))
                .unwrap_or(&[]);
            cells
                .iter()
                .rev()
                .find(|cell| !cell.images.is_empty() || !cell.displays.is_empty())
        });
    let picture: Option<(u64, &str)> = newest.and_then(|cell| match cell.images.last() {
        Some(image) => Some((u64::try_from(image.len()).unwrap_or(0), image.as_str())),
        None => {
            let (_, page) = app.state.notebook_page.as_ref()?;
            let (seq, png) = page.frame()?;
            Some((seq | 1 << 63, png))
        }
    });
    let want = picture.and_then(|(frame, png)| {
        let pane_id = focused?;
        Some((pane_id, (notebook_half(app, pane_id)?, frame, png)))
    });
    let out = std::cell::RefCell::new(out);
    crate::placed::reconcile(
        want,
        &mut app.notebook_image,
        &mut |_: PaneId, old| crate::kitty::next_notebook_id(old),
        &mut |_: PaneId, rect: ratatui::layout::Rect, image: &&str, id: u32| {
            crate::kitty::place_png(&mut *out.borrow_mut(), id, image, rect).is_ok()
        },
        &mut |_: PaneId, id: u32| {
            let _ = yi_tui::orb::kitty::delete_id(&mut *out.borrow_mut(), id);
        },
    );
}

fn restore_terminal() {
    let mut stdout = std::io::stdout();
    let _ = stdout.execute(ratatui::crossterm::event::PopKeyboardEnhancementFlags);
    let _ = stdout.execute(ratatui::crossterm::event::DisableFocusChange);
    let _ = stdout.execute(ratatui::crossterm::event::DisableMouseCapture);
    let _ = stdout.execute(DisableBracketedPaste);
    let _ = stdout.execute(LeaveAlternateScreen);
    let _ = disable_raw_mode();
}

fn teardown(
    app: &mut App,
    outbound: &Outbound,
    events: std::sync::mpsc::Receiver<ClientEvent>,
    threads: client::ClientThreads,
) {
    app.cancel_asks(outbound);
    app.flush_drafts(outbound);
    outbound.shutdown();
    drop(events);
    // The writer first: it closes the socket, which is what ends the reader.
    join_all([threads.writer, threads.reader]);
}

fn join_all<const N: usize>(threads: [Option<std::thread::JoinHandle<()>>; N]) {
    for thread in threads.into_iter().flatten() {
        join_within(thread, LEAVE);
    }
}

fn drive_idle(app: &App) -> bool {
    app.state
        .focused_session()
        .as_ref()
        .and_then(|id| app.state.sessions.get(id))
        .is_some_and(|row| row.status == SessionStatus::Working)
        || app.chat_running()
        || app.state.link == Link::Connecting
}

/// Invariant: a script waits up to 2 s for the daemon's hello and first session list.
fn settle_opening(
    app: &mut App,
    outbound: &Outbound,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
    restart: Option<&Restart>,
) {
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until && (app.state.link == Link::Connecting || !app.pending.is_empty())
    {
        drain_headless(app, outbound, events, restart);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn drain_headless(
    app: &mut App,
    outbound: &Outbound,
    events: &std::sync::mpsc::Receiver<ClientEvent>,
    restart: Option<&Restart>,
) {
    let connected = drain(app, outbound, events);
    if restart_due(app, connected, restart) {
        eprintln!("console: this program's file was replaced; a headless console carries on");
    }
}

/// The same loop over an in-memory screen, driven by a script (the
/// .ruler/085-tui.md drive contract for this crate).
pub fn run_headless(options: &ConsoleOptions, drive: DriveOptions) -> i32 {
    let theme = Theme::new(ColorTier::Ansi16, true).carded(options.theme.as_ref());
    let (event_tx, events) = client::events();
    let (outbound, threads) =
        client::spawn_restarting(options.link.clone(), event_tx.clone(), None);
    let mut app = App::new(options.root.clone(), theme);
    app.wake = Some(event_tx);
    app.osc_flavor = notify::OscFlavor::Osc9;
    if drive
        .script
        .iter()
        .any(|step| matches!(step, ConsoleStep::Tui(Step::Tick(_))))
    {
        app.clock = yi_tui::motion::Clock::Fixed(Instant::now());
    }
    configure(&mut app, options);
    let width = drive.width.max(20);
    let height = drive.height.max(8);
    let backend = match RecordingBackend::new(width, height, drive.record.as_deref(), theme.tier) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("error: headless backend: {error}");
            return 1;
        }
    };
    let mut terminal = match Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            eprintln!("error: headless terminal: {error}");
            return 1;
        }
    };
    if let Some(dir) = &drive.frames_dir
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        eprintln!("error: frames dir: {error}");
        return 1;
    }

    let (mut frame_index, mut last_frame) = (0_u32, String::new());
    let mut steps = drive.script.into_iter();
    let mut current: Option<(ConsoleStep, Instant)> = None;
    let deadline = Deadline::new(drive.deadline_secs);
    let (mut exit_code, mut type_ms, mut pending_snap) = (0, 0, None);

    let restart = options.restart.as_ref();
    settle_opening(&mut app, &outbound, &events, restart);
    while !app.state.quit {
        if deadline.passed() {
            deadline.report();
            exit_code = 1;
            break;
        }
        drain_headless(&mut app, &outbound, &events, restart);

        let step = match current.take() {
            Some(pending) => pending,
            None => match steps.next() {
                Some(step) => (step, Instant::now()),
                None => break,
            },
        };
        match step {
            (
                step @ (ConsoleStep::Mouse(..)
                | ConsoleStep::Cmd(_)
                | ConsoleStep::Paste(_)
                | ConsoleStep::Window(_)
                | ConsoleStep::Tui(Step::Key(_))),
                _,
            ) => {
                if let Some(event) = input_event(&step) {
                    app.handle_event(&outbound, event);
                }
            }
            (ConsoleStep::Tui(Step::Click(..)), _) => {}
            (ConsoleStep::Tui(Step::TypeMs(ms)), _) => type_ms = ms,
            (ConsoleStep::Tui(Step::Snap(name)), _) => pending_snap = Some(name),
            (ConsoleStep::Tui(Step::Tick(ms)), _) => tick(&mut app, &outbound, &events, ms),
            (ConsoleStep::Tui(Step::Hold(..) | Step::Release), _) => {}
            (ConsoleStep::Tui(Step::Type(text)), _) => {
                for event in typed_events(&text) {
                    app.handle_event(&outbound, event);
                    if type_ms > 0 {
                        std::thread::sleep(Duration::from_millis(type_ms));
                        if deadline.passed() {
                            break;
                        }
                    }
                }
            }
            (ConsoleStep::Tui(Step::Wait(ms)), started) => {
                if started.elapsed() < Duration::from_millis(ms) {
                    current = Some((ConsoleStep::Tui(Step::Wait(ms)), started));
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            step @ (ConsoleStep::Tui(Step::WaitIdle(ms)), started) => {
                match poll_condition(!drive_idle(&app), started, ms, "wait-idle") {
                    WaitPoll::Retry => current = Some(step),
                    WaitPoll::Failed(error) => {
                        eprintln!("error: {error}");
                        exit_code = 1;
                    }
                    WaitPoll::Done => {}
                }
            }
            (ConsoleStep::Tui(step @ (Step::WaitFrame(..) | Step::WaitRow(..))), started) => {
                if let Some((ms, present, text, whole)) = yi_tui::drive::wait_parts(&step) {
                    let shown =
                        yi_tui::drive::frame_matches(terminal.backend(), text, whole) == present;
                    match poll_condition(shown, started, ms, &format!("{step:?}")) {
                        WaitPoll::Done => {}
                        WaitPoll::Retry => current = Some((ConsoleStep::Tui(step), started)),
                        WaitPoll::Failed(error) => {
                            eprintln!("error: {error}");
                            exit_code = 1;
                        }
                    }
                }
            }
            (ConsoleStep::Tui(Step::Quit), _) => break,
        }

        app.dirty = true;
        if draw(&mut app, &mut terminal, &theme).is_err() {
            exit_code = 1;
            break;
        }
        if let Err(error) = keep_frame(
            drive.frames_dir.as_deref(),
            terminal.backend(),
            &mut last_frame,
            &mut frame_index,
            pending_snap.take(),
        )
        .and_then(|()| keep_osc(drive.frames_dir.as_deref(), &mut app.osc_out))
        {
            eprintln!("error: {error}");
            exit_code = 1;
            break;
        }
    }

    teardown(&mut app, &outbound, events, threads);
    exit_code
}

fn configure(app: &mut App, options: &ConsoleOptions) {
    app.autostart = options.autostart;
    app.version.clone_from(&options.version);
    app.update_daemon.clone_from(&options.update_daemon);
    app.state.auto_side = options.auto_side;
    app.state.auto_watch = options.auto_watch;
    app.state.sound = options.sound;
    app.state.title_start = app.clock.now();
    app.state.title = options
        .title
        .as_ref()
        .and_then(|title| yi_tui::title::pick(&title.weights, title.seed));
    app.state.open_apps = options.open_apps.clone();
    app.state.sidebar = options.sidebar;
    app.state.side.order = options.project_order.clone();
    app.state.side.saved = options.project_order.clone();
    app.state.chat_pace = options.pace;
    app.state.chat_follow = options.follow;
    app.state.chat_subagent_linger = options.subagent_linger;
    app.state.chat_assist = options.assist.clone();
    app.state.follow_fallback = options.follow;
    app.state.home.clone_from(&options.home);
    app.state.remote.clone_from(&options.remote);
    app.state.chrome = crate::browser::Chrome::new(
        options.engine,
        options.browser.clone(),
        options.chrome_pin.clone(),
    );
    app.launch_mode.clone_from(&options.mode);
}

/// What the console wrote outside the grid (clipboard, title), kept beside the frames; the
/// leading dot sorts it ahead of them, so the last file stays the last frame.
fn keep_osc(dir: Option<&std::path::Path>, osc: &mut Vec<String>) -> Result<(), String> {
    let Some(dir) = dir.filter(|_| !osc.is_empty()) else {
        return Ok(());
    };
    let text: String = osc.drain(..).map(|sequence| sequence + "\n").collect();
    let path = dir.join(".osc.log");
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()))
        .map_err(|error| format!("osc log {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn screen(terminal: &Terminal<ratatui::backend::TestBackend>) -> String {
        let cells = terminal.backend().buffer().content();
        cells.iter().map(ratatui::buffer::Cell::symbol).collect()
    }

    fn notebook_app(
        image: &str,
    ) -> Result<(App, Theme, Terminal<ratatui::backend::TestBackend>), Box<dyn std::error::Error>>
    {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        notebook_pane(&mut app, home, image);
        let terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        Ok((app, theme, terminal))
    }

    fn stream(app: &mut App) -> String {
        let mut out = Vec::new();
        place_notebook_image(app, &mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn notebook_pane(app: &mut App, pane_id: crate::layout::PaneId, image: &str) {
        let session = crate::model::SessionId(format!("s-nb-{}", app.state.notebooks.len()));
        if let Some(pane) = app.state.panes.get_mut(&pane_id) {
            pane.content = crate::model::PaneContent::Notebook {
                session: Some(session.clone()),
                full: false,
                drawn: None,
            };
        }
        app.state.notebooks.insert(
            session,
            vec![crate::model::NbCell {
                images: vec![image.to_owned()],
                ..crate::model::NbCell::default()
            }],
        );
    }

    /// Dies with a chime asked for and never played, or played again on the next frame.
    #[test]
    fn a_due_chime_plays_once_with_the_frame() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, _theme, mut terminal) = notebook_app("iVBORw0KGgo=")?;
        let mut scheduler = yi_tui::frame::FrameScheduler::default();
        let mut owners = crate::app::ids::Owners::default();
        let mut played = 0;
        for due in [false, true, false] {
            app.chime.due |= due;
            let out = &mut Vec::new();
            step_frame(
                &mut app,
                &mut terminal,
                &mut scheduler,
                &mut owners,
                out,
                || played += 1,
            )?;
        }
        assert_eq!(played, 1);
        Ok(())
    }

    /// Incident: a same-size resize now draws a clear, which takes the kitty image with it,
    /// while the cache still said placed, so the notebook image never came back.
    #[test]
    fn a_resize_places_the_notebook_image_again() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, theme, mut terminal) = notebook_app("iVBORw0KGgo=")?;
        let placed = |app: &mut App| {
            let mut out = Vec::new();
            place_notebook_image(app, &mut out);
            String::from_utf8_lossy(&out).contains("a=p,")
        };
        draw(&mut app, &mut terminal, &theme)?;
        assert!(placed(&mut app), "placed once drawn");
        assert!(!placed(&mut app), "an unchanged frame writes nothing");
        let (events, _received) = client::events();
        let socket = std::env::temp_dir().join("yi-notebook-resize-no-daemon.sock");
        let (outbound, _threads) = client::spawn(socket, events);
        app.handle_event(&outbound, CtEvent::Resize(100, 30));
        outbound.shutdown();
        draw(&mut app, &mut terminal, &theme)?;
        assert!(placed(&mut app), "placed again after the clear");
        Ok(())
    }

    /// Round-9 review (#1386): a changed notebook image placed the new id and then
    /// deleted it, so the image vanished after the first content change.
    #[test]
    fn a_changed_notebook_image_places_and_keeps_the_new_id()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, theme, mut terminal) = notebook_app("iVBORw0KGgo=")?;
        draw(&mut app, &mut terminal, &theme)?;
        let first = stream(&mut app);
        assert!(first.contains("a=p,i=7701,"), "{first:?}");
        let cells = (app.state.notebooks.values_mut().next()).ok_or("a notebook")?;
        cells[0].images[0] =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAAAElFTkSuQmCC".to_owned();
        app.dirty = true;
        draw(&mut app, &mut terminal, &theme)?;
        let second = stream(&mut app);
        assert!(second.contains("a=p,i=7702,"), "{second:?}");
        assert!(
            !second.contains("a=d,d=I,i=7702"),
            "the repaint deleted the id it just placed: {second:?}"
        );
        Ok(())
    }

    /// Round-11 review (#1386): the placement cache was keyed by one slot, so focus moving
    /// between two notebook panes with equal-rect, equal-length images skipped the repaint
    /// and the newly focused pane kept showing the other pane's image.
    #[test]
    fn a_focused_pane_places_its_own_image_and_deletes_the_other_pane_id()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, theme, mut terminal) = notebook_app("iVBORw0KGgo=")?;
        let other = app
            .state
            .split_focused(ratatui::layout::Direction::Horizontal)
            .ok_or("a split")?;
        notebook_pane(&mut app, other, "AAAAAAAAAAA=");
        let Some(tab) = app.state.tab_mut() else {
            return Err("a tab".into());
        };
        tab.zoomed = true;
        tab.layout.focus_direction(
            crate::layout::NavDirection::Left,
            ratatui::layout::Rect::new(0, 0, 200, 100),
        );
        app.dirty = true;
        draw(&mut app, &mut terminal, &theme)?;
        let first = stream(&mut app);
        assert!(first.contains("m=0;iVBORw0KGgo="), "{first:?}");
        let tab = app.state.tab_mut().ok_or("a tab")?;
        tab.layout.focus_direction(
            crate::layout::NavDirection::Right,
            ratatui::layout::Rect::new(0, 0, 200, 100),
        );
        app.dirty = true;
        draw(&mut app, &mut terminal, &theme)?;
        let second = stream(&mut app);
        assert!(
            second.contains("m=0;AAAAAAAAAAA="),
            "the focused pane placed its own image: {second:?}"
        );
        assert!(
            second.contains("a=d,d=I,i=7701"),
            "the unfocused pane's id was not deleted: {second:?}"
        );
        Ok(())
    }

    #[test]
    fn v_on_the_notebook_shows_the_code_rows_its_cap_cut() -> Result<(), Box<dyn std::error::Error>>
    {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.state.zone = crate::model::Zone::Panes;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let session = crate::model::SessionId("s-nb".to_owned());
        if let Some(pane) = app.state.panes.get_mut(&home) {
            pane.content = crate::model::PaneContent::Notebook {
                session: Some(session.clone()),
                full: false,
                drawn: None,
            };
        }
        app.state.notebooks.insert(
            session,
            vec![crate::model::NbCell {
                number: 1,
                code: (1..=30).map(|n| format!("x{n} = {n}\n")).collect(),
                ..crate::model::NbCell::default()
            }],
        );
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 40))?;
        draw(&mut app, &mut terminal, &theme)?;
        let before = screen(&terminal);
        assert!(before.contains("[…] code first 24 of 30 lines"), "{before}");
        assert!(!before.contains("x30 = 30"), "{before}");
        let (events, _received) = client::events();
        let socket = std::env::temp_dir().join("yi-notebook-full-no-daemon.sock");
        let (outbound, _threads) = client::spawn(socket, events);
        let v = ratatui::crossterm::event::KeyEvent::from(
            ratatui::crossterm::event::KeyCode::Char('v'),
        );
        app.handle_event(&outbound, CtEvent::Key(v));
        outbound.shutdown();
        draw(&mut app, &mut terminal, &theme)?;
        let after = screen(&terminal);
        assert!(after.contains("x30 = 30"), "{after}");
        assert!(!after.contains("[…]"), "{after}");
        Ok(())
    }

    /// A show answered just before an unknown request: the dropped count held the bottom row,
    /// and "the agent added … as a tab" never reached the screen.
    #[test]
    fn a_notice_shows_beside_a_dropped_frame_count() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.state.dropped_frames = 1;
        app.flash = Some((
            "the agent added Cargo.toml as a tab".to_owned(),
            app.clock.now(),
        ));
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30))?;
        draw(&mut app, &mut terminal, &theme)?;
        let screen = screen(&terminal);
        assert!(screen.contains("dropped:1"), "{screen}");
        assert!(
            screen.contains("the agent added Cargo.toml as a tab"),
            "{screen}"
        );
        Ok(())
    }

    /// Dies with an image written after the frame's update closed: a presented frame then
    /// showed it on its old rows over text that had moved, 19 times in one measured reply.
    #[test]
    fn a_frame_places_its_images_inside_its_own_update() -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.kitty = true;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let session = crate::model::SessionId("s-nb".to_owned());
        if let Some(pane) = app.state.panes.get_mut(&home) {
            pane.content = crate::model::PaneContent::Notebook {
                session: Some(session.clone()),
                full: false,
                drawn: None,
            };
        }
        app.state.notebooks.insert(
            session,
            vec![crate::model::NbCell {
                images: vec!["iVBORw0KGgo=".to_owned()],
                ..crate::model::NbCell::default()
            }],
        );
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        let mut out = Vec::new();
        present(
            &mut app,
            &mut terminal,
            &theme,
            &mut std::collections::HashMap::new(),
            &mut out,
        )?;
        let out = String::from_utf8_lossy(&out);
        let open = out.find("\u{1b}[?2026h").ok_or("no update opened")?;
        let place = out.find("a=p,").ok_or("the image was not placed")?;
        let close = out.rfind("\u{1b}[?2026l").ok_or("no update closed")?;
        assert!(open < place && place < close, "{out:?}");
        Ok(())
    }

    #[test]
    fn the_gear_is_placed_as_an_image_and_a_popup_hides_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.kitty = true;
        app.state.link = crate::model::Link::Connected;
        app.state
            .split_focused(ratatui::layout::Direction::Horizontal);
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        let mut out = Vec::new();
        present(
            &mut app,
            &mut terminal,
            &theme,
            &mut std::collections::HashMap::new(),
            &mut out,
        )?;
        let out = String::from_utf8_lossy(&out);
        assert_eq!(
            out.matches("c=3,r=1").count(),
            2,
            "a close image per pane: {out:?}"
        );
        let hints = app.hits.as_ref().map_or(0, |hits| hits.hint_buttons.len());
        assert!(hints >= 5, "the keys that fit are buttons: {hints}");
        let caps = 2 + 2 * hints;
        assert_eq!(
            out.matches("a=t,").count(),
            3 + caps,
            "gear, closers, dock and key caps"
        );
        assert!(out.contains("a=t,i=8000"), "{out:?}");
        assert!(out.contains("a=p,i=8000,p=1,q=2,C=1,c=4,r=3"), "{out:?}");
        let hits = app.hits.as_ref();
        let gear = hits.and_then(|hits| hits.gear).ok_or("no gear")?;
        assert_eq!(gear.height, 3);
        if let Some(hits) = app.hits.as_mut() {
            hits.overlays = vec![gear];
        }
        let mut covered = Vec::new();
        place_avatars(&mut app, &mut covered);
        let covered = String::from_utf8_lossy(&covered);
        assert!(covered.contains("a=d,d=I,i=8000"), "{covered:?}");
        Ok(())
    }

    #[test]
    fn the_hovered_keycap_lightens_and_the_rest_keep_their_colour()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        app.state.link = crate::model::Link::Connected;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 30))?;
        let key_bg = |t: &Terminal<ratatui::backend::TestBackend>, at: ratatui::layout::Rect| {
            let cell = t.backend().buffer().cell((at.x.saturating_add(2), at.y));
            cell.map(|cell| cell.bg)
        };
        draw(&mut app, &mut terminal, &theme)?;
        let hits = app.hits.as_ref();
        let buttons = hits.map(|h| h.hint_buttons.clone()).unwrap_or_default();
        let first = buttons.first().ok_or("no hint")?.0;
        let second = buttons.get(1).ok_or("one hint")?.0;
        let rest = (key_bg(&terminal, first), key_bg(&terminal, second));
        assert_ne!(rest.0, rest.1, "each keycap wears its own colour");
        let (events, _received) = client::events();
        let socket = std::env::temp_dir().join("yi-hover-no-daemon.sock");
        let (outbound, _threads) = client::spawn(socket, events);
        let moved = |column, row| {
            CtEvent::Mouse(ratatui::crossterm::event::MouseEvent {
                kind: ratatui::crossterm::event::MouseEventKind::Moved,
                column,
                row,
                modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
            })
        };
        app.handle_event(&outbound, moved(second.x.saturating_add(4), second.y));
        outbound.shutdown();
        assert!(app.dirty, "entering a keycap redraws");
        draw(&mut app, &mut terminal, &theme)?;
        assert_eq!(
            key_bg(&terminal, first),
            rest.0,
            "a keycap the pointer is not on keeps its colour"
        );
        let lit = key_bg(&terminal, second).ok_or("no cell")?;
        assert_ne!(Some(lit), rest.1, "the hovered keycap lightens");
        Ok(())
    }

    /// Incident: the daemon names a session from its first prompt, so `BEL ESC]52;…` in it
    /// ended the title early and made the terminal write the clipboard.
    #[test]
    fn a_session_name_cannot_end_the_window_title() -> Result<(), Box<dyn std::error::Error>> {
        let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
        let id = crate::model::SessionId("s-evil".to_owned());
        app.state.upsert_row(crate::model::SessionRow {
            id: id.clone(),
            root: "/repo".to_owned(),
            status: SessionStatus::Idle,
            attached: true,
            name: Some("Fix bug\u{7}\u{1b}]52;c;ZWNobyBwd25lZA==\u{7} now".to_owned()),
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        });
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        if let Some(pane) = app.state.panes.get_mut(&home) {
            pane.content = crate::model::PaneContent::Session {
                session: Some(id),
                chat: None,
            };
        }
        set_window_title(&mut app);
        let osc = app.osc_out.first().ok_or("no title written")?;
        let inner = osc
            .strip_prefix("\u{1b}]2;")
            .and_then(|rest| rest.strip_suffix('\u{7}'));
        assert_eq!(
            inner,
            Some("Yi > Fix bug]52;c;ZWNobyBwd25lZA== now"),
            "{osc:?}"
        );
        Ok(())
    }
}
