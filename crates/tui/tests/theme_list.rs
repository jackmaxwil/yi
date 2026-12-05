//! `/theme`: a preview repaints the live rows only, and every close but Enter puts the palette back.
use crate::common::{self, VT100Backend};
use crate::scratch::Scratch;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use tokio::sync::mpsc::UnboundedSender;
use yi_tui::Command;
use yi_tui::app::App;
use yi_tui::terminal::Terminal;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// dark-nord's accent (`nord8`, #88c0d0) and the built-in truecolor dark accent (#82aaff).
const NORD: &str = "38;2;136;192;208";
const BUILT: &str = "38;2;130;170;255";

/// `/theme` reads `~/.yi/config.json` and `~/.yi/themes`, so the run's own files must not steer it.
fn own_home() -> std::io::Result<(Scratch, std::path::PathBuf)> {
    let scratch = Scratch::new("yi-theme-list")?;
    let home = scratch.home()?;
    // Invariant: nextest runs one test per process and the fallback lane one thread.
    unsafe { std::env::set_var("HOME", &home) };
    Ok((scratch, home))
}

fn keys(app: &mut App, tx: &UnboundedSender<Command>, codes: impl IntoIterator<Item = KeyCode>) {
    for code in codes {
        let event = Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        yi_tui::input::handle_terminal_event(app, tx, event);
    }
}

fn typed(text: &str) -> Vec<KeyCode> {
    text.chars().map(KeyCode::Char).collect()
}

fn frame(app: &mut App, terminal: &mut Terminal<VT100Backend>) -> String {
    yi_tui::render::draw(app, terminal, None);
    terminal.backend_mut().take_written()
}

fn listed(
    app: &mut App,
    tx: &UnboundedSender<Command>,
    terminal: &mut Terminal<VT100Backend>,
) -> String {
    keys(app, tx, typed("/theme"));
    keys(app, tx, [KeyCode::Enter]);
    keys(app, tx, typed("dark-nord"));
    frame(app, terminal)
}

#[test]
fn a_preview_repaints_the_live_rows_and_esc_puts_the_palette_back() -> TestResult {
    let (_scratch, _home) = own_home()?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = common::app();
    let mut terminal = Terminal::new(VT100Backend::with_scrollback(80, 24, 200), 4)?;
    app.notice("a row already in scrollback");
    frame(&mut app, &mut terminal);
    let before = terminal.backend().transcript();
    let previewed = listed(&mut app, &tx, &mut terminal);
    assert!(
        previewed.contains(NORD),
        "the selected name wears its own accent: {previewed:?}"
    );
    assert!(
        !previewed.contains("\x1b[3J"),
        "a preview erased scrollback: {previewed:?}"
    );
    assert_eq!(terminal.backend().transcript().first(), before.first());
    keys(&mut app, &tx, [KeyCode::Esc]);
    frame(&mut app, &mut terminal);
    keys(&mut app, &tx, typed("/"));
    let restored = frame(&mut app, &mut terminal);
    assert!(
        restored.contains(BUILT) && !restored.contains(NORD),
        "{restored:?}"
    );
    Ok(())
}

#[test]
fn an_approval_over_an_open_theme_list_puts_the_palette_back() -> TestResult {
    let (_scratch, _home) = own_home()?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = common::app();
    let mut terminal = Terminal::new(VT100Backend::new(80, 24), 4)?;
    assert!(listed(&mut app, &tx, &mut terminal).contains(NORD));
    let (reply, _answered) = std::sync::mpsc::channel();
    app.open_approval(yi_tui::AskRequest {
        title: "bash requires permission".to_owned(),
        description: "make build".to_owned(),
        grants: Vec::new(),
        reply,
        tool_call_id: Some("c1".to_owned()),
    });
    let asked = frame(&mut app, &mut terminal);
    assert!(asked.contains(BUILT) && !asked.contains(NORD), "{asked:?}");
    Ok(())
}

#[test]
fn a_new_palette_leaves_a_scrolled_pane_where_it_was() {
    use ratatui::{buffer::Buffer, layout::Rect};
    let mut app = common::app();
    for row in 0..60 {
        app.notice(format!("row {row}"));
    }
    let area = Rect::new(0, 0, 80, 20);
    let mut buffer = Buffer::empty(area);
    let mut scroll = 12;
    let _ = yi_tui::render::paint_pane(&mut app, None, &mut buffer, area, &mut scroll);
    let held = scroll;
    let light = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, false);
    app.set_theme(light);
    let _ = yi_tui::render::paint_pane(&mut app, None, &mut buffer, area, &mut scroll);
    assert_eq!(
        (held, scroll),
        (12, 12),
        "a palette change jumped the pane to its bottom"
    );
}

#[test]
fn a_new_palette_keeps_the_tool_color_setting() {
    for switches in [(false, true), (true, false)] {
        let mut coloured = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        (coloured.call_color, coloured.result_color) = switches;
        let mut app = App::new(
            common::options(),
            coloured,
            yi_tui::keymap::default_keymap(),
            80,
        );
        let light = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, false);
        app.set_theme(light);
        assert_eq!(
            app.card_colours(),
            switches,
            "a palette change reset the tool card settings"
        );
    }
}

#[test]
fn enter_in_theme_saves_the_name_for_this_terminals_ground() -> TestResult {
    let (_scratch, home) = own_home()?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = common::app();
    let mut terminal = Terminal::new(VT100Backend::new(80, 24), 4)?;
    listed(&mut app, &tx, &mut terminal);
    keys(&mut app, &tx, [KeyCode::Enter]);
    let rows = yi_runtime::settings::current(&home)?;
    let saved = |id: &str| {
        rows.iter()
            .find(|row| row.id == id)
            .map(|row| row.value.clone())
    };
    assert_eq!(saved("theme.dark"), Some(serde_json::json!("dark-nord")));
    assert_eq!(saved("theme.light"), Some(serde_json::Value::Null));
    Ok(())
}

#[test]
fn a_launch_paints_the_theme_config_names_for_its_ground() -> TestResult {
    let (_scratch, home) = own_home()?;
    let themes = home.join(".yi/themes");
    std::fs::create_dir_all(&themes)?;
    std::fs::write(
        themes.join("mine.json"),
        r##"{"colors":{"accent":"#010203"}}"##,
    )?;
    std::fs::write(
        themes.join("theirs.json"),
        r##"{"colors":{"accent":"#040506"}}"##,
    )?;
    let config = yi_types::config::ThemeConfig {
        dark: Some("mine".to_owned()),
        light: Some("theirs".to_owned()),
        ..Default::default()
    };
    let mut painted = Vec::new();
    for ground in ["15;0", "0;15"] {
        // Invariant: nextest runs one test per process and the fallback lane one thread.
        unsafe {
            std::env::set_var("COLORTERM", "truecolor");
            std::env::set_var("COLORFGBG", ground);
        }
        painted.push(yi_tui::theme_file::startup(Some(&config)).accent);
    }
    let (dark, light) = (Color::Rgb(1, 2, 3), Color::Rgb(4, 5, 6));
    assert_eq!(painted, [dark, light], "a dark then a light terminal");
    // (toolColor, callColor, resultColor) as config.json holds them, and what a card then wears.
    for (set, want) in [
        ((None, None, None), (true, false)),
        ((Some(false), None, None), (false, false)),
        ((None, Some(false), None), (false, false)),
        ((None, None, Some(false)), (true, false)),
        ((None, None, Some(true)), (true, true)),
        ((Some(false), Some(true), None), (true, false)),
        ((Some(false), None, Some(true)), (false, true)),
        ((Some(true), Some(false), Some(false)), (false, false)),
        ((Some(true), None, None), (true, true)),
    ] {
        let config = yi_types::config::ThemeConfig {
            tool_color: set.0,
            call_color: set.1,
            result_color: set.2,
            ..config.clone()
        };
        let theme = yi_tui::theme_file::startup(Some(&config));
        assert_eq!((theme.call_color, theme.result_color), want, "{set:?}");
    }
    Ok(())
}
