use std::error::Error;
use std::ops::Range;
use std::sync::Arc;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tokio::sync::mpsc::UnboundedSender;
use yi_tui::Command;
use yi_tui::app::{App, TuiOptions};
use yi_tui::assist::{Ask, Assist, AssistSettings, Engine, Words, shortcode_before};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::composer::Composer;
use yi_tui::keymap::default_keymap;

use crate::common;
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// A dictionary with one rule: three equal letters in a row are a typo, and the word with that
/// run cut to two is its correction and only guess. It completes from a fixed word list.
struct Fake(&'static [&'static str]);

fn collapse(word: &str) -> Option<String> {
    let chars: Vec<char> = word.chars().collect();
    let tripled = chars.windows(3).any(|w| w[0] == w[1] && w[1] == w[2]);
    let kept =
        (0..chars.len()).filter(|&i| i < 2 || chars[i - 1] != chars[i] || chars[i - 2] != chars[i]);
    tripled.then(|| kept.map(|i| chars[i]).collect())
}

impl Engine for Fake {
    fn typos(&mut self, line: &str) -> Option<Vec<Range<usize>>> {
        let mut spans = Vec::new();
        let mut at = 0;
        for word in line.split(|ch: char| !ch.is_alphabetic()) {
            let len = word.chars().count();
            if collapse(word).is_some() {
                spans.push(at..at + len);
            }
            at += len + 1;
        }
        Some(spans)
    }

    fn words(&mut self, ask: Ask, text: &str) -> Option<Vec<String>> {
        Some(match ask {
            Ask::Complete => (self.0.iter())
                .filter(|w| w.starts_with(text))
                .map(|w| (*w).to_owned())
                .collect(),
            Ask::Guesses | Ask::Correct => collapse(text).into_iter().collect(),
            Ask::Check => Vec::new(),
        })
    }
}

/// A spell checker that never answers: `alive` says whether it is still trying.
struct Mute(bool);

impl Engine for Mute {
    fn typos(&mut self, _: &str) -> Option<Vec<Range<usize>>> {
        None
    }

    fn words(&mut self, _: Ask, _: &str) -> Option<Vec<String>> {
        None
    }

    fn alive(&self) -> bool {
        self.0
    }
}

fn assist(words: &'static [&'static str], autocorrect: bool) -> Assist {
    let settings = AssistSettings {
        autocorrect,
        ..AssistSettings::DEFAULT
    };
    Assist::new(settings, Some(Box::new(Fake(words))), Arc::default())
}

fn app_in(cwd: &str, assist: Assist) -> App {
    let options = TuiOptions {
        session_name: "assist".to_owned(),
        cwd: cwd.to_owned(),
        ..common::options()
    };
    let mut app = App::new(
        options,
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        80,
    );
    app.set_assist(assist);
    app
}

fn press(app: &mut App, tx: &UnboundedSender<Command>, code: KeyCode, modifiers: KeyModifiers) {
    yi_tui::input::handle_terminal_event(app, tx, Event::Key(KeyEvent::new(code, modifiers)));
}

fn key(app: &mut App, tx: &UnboundedSender<Command>, code: KeyCode) {
    press(app, tx, code, KeyModifiers::NONE);
}

fn type_text(app: &mut App, tx: &UnboundedSender<Command>, text: &str) {
    for ch in text.chars() {
        key(app, tx, KeyCode::Char(ch));
    }
}

fn paste(app: &mut App, tx: &UnboundedSender<Command>, text: &str) {
    yi_tui::input::handle_terminal_event(app, tx, Event::Paste(text.to_owned()));
}

/// The marked runs of `text` with the cursor at its end, painted the way the box paints them.
fn marked(text: &str) -> Vec<String> {
    let mut composer = Composer::default();
    composer.set_assist(assist(&[], false));
    composer.set_text(text);
    composer.sync_assist("/tmp");
    composer.set_typo_style(yi_tui::assist::spell_style(ratatui::style::Color::Red));
    let height = composer.layout(60, 40);
    composer.set_frame(Style::default(), Style::default(), Style::default(), None);
    let mut buffer = Buffer::empty(Rect::new(0, 0, 60, height));
    composer.render(Rect::new(0, 0, 60, height), &mut buffer);
    let under = |x: u16, y: u16| {
        buffer
            .cell((x, y))
            .is_some_and(|c| c.modifier.contains(Modifier::UNDERLINED))
    };
    let row = |y: u16| -> String {
        (0..60)
            .filter(|x| under(*x, y))
            .filter_map(|x| buffer.cell((x, y)).map(|c| c.symbol().to_owned()))
            .collect()
    };
    (0..height).map(row).filter(|run| !run.is_empty()).collect()
}

/// Dies with code words underlined: a word inside a fenced block, a path, a snake name or an
/// inline span was checked like prose, and each line of a fence was masked on its own.
#[test]
fn typo_marks_fall_on_prose_and_never_on_code() {
    assert_eq!(marked("see helllo now"), ["helllo"]);
    assert!(
        marked("helllo").is_empty(),
        "the word still being typed is left alone"
    );
    for code in [
        "`helllo` ",
        "foo_barrr ",
        "src/helllo.rs ",
        "/helllo ",
        "hellloWorld ",
    ] {
        assert!(marked(code).is_empty(), "{code}");
    }
    let fenced = "the sshh moment:\n```rust\nlet helllo = 1;\nfn mmmain() {}\n```\nand thhhen ";
    assert_eq!(marked(fenced), ["thhhen"]);
}

/// Dies with Tab inserting a ghost nobody saw: with the cursor two letters before a word's end
/// the old ghost was that word's tail, and Tab turned `hello` into `hello lo`.
#[test]
fn tab_takes_only_a_drawn_ghost_and_one_undo_removes_it() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&["zzqhello"], false));
    type_text(&mut app, &tx, "zzqh");
    assert!(app.ghost_showing());
    key(&mut app, &tx, KeyCode::Tab);
    assert_eq!(app.composer_text(), "zzqhello ");
    press(&mut app, &tx, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.composer_text(), "zzqh");

    let mut mid = app_in("/tmp", assist(&["zzqhello"], false));
    type_text(&mut mid, &tx, "zzqhel");
    key(&mut mid, &tx, KeyCode::Left);
    key(&mut mid, &tx, KeyCode::Left);
    assert!(!mid.ghost_showing(), "no ghost is drawn mid-word");
    key(&mut mid, &tx, KeyCode::Tab);
    assert!(
        !mid.composer_text().contains("lo"),
        "{:?}",
        mid.composer_text()
    );
    Ok(())
}

/// Dies with one ctrl+z leaving the user's text half gone: a replacement was a delete and an
/// insert, so `ship :rocket:` undid to `ship ` and a correction undid only its space.
#[test]
fn a_replacement_is_one_undo_step_that_puts_back_what_was_typed() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let dir = Scratch::new("yi-assist-undo")?;
    std::fs::write(dir.join("main.rs"), "")?;
    let at = dir.display().to_string();
    for (on, typed, then, rows) in [
        (true, "say helllo ", "say hello ", 1),
        (false, "ship :rocket:", "ship 🚀", 1),
        (false, "fix @ma", "fix main.rs ", 2),
    ] {
        let mut app = app_in(&at, assist(&[], on));
        type_text(&mut app, &tx, typed);
        if rows == 2 {
            key(&mut app, &tx, KeyCode::Tab);
        }
        assert_eq!(app.composer_text(), then);
        press(&mut app, &tx, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.composer_text(), typed);
        let redo = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        press(&mut app, &tx, KeyCode::Char('z'), redo);
        assert_eq!(app.composer_text(), then);
        press(&mut app, &tx, KeyCode::Char('z'), KeyModifiers::CONTROL);
        type_text(&mut app, &tx, "x");
        assert_eq!(
            app.composer_text(),
            format!("{typed}x"),
            "the cursor came back"
        );
    }
    Ok(())
}

/// Dies with autocorrect rewriting a word nobody asked it to, or doing nothing once asked.
#[test]
fn autocorrect_rewrites_on_space_only_when_on() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut off = app_in("/tmp", assist(&[], false));
    type_text(&mut off, &tx, "helllo ");
    assert_eq!(off.composer_text(), "helllo ");
    let mut on = app_in("/tmp", assist(&[], true));
    type_text(&mut on, &tx, "say helllo ");
    assert_eq!(on.composer_text(), "say hello ");
}

/// Dies with ctrl+. showing nothing, or Enter on a guess replacing the wrong span.
#[test]
fn ctrl_dot_lists_guesses_and_enter_takes_one() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&[], false));
    type_text(&mut app, &tx, "a helllo");
    press(&mut app, &tx, KeyCode::Char('.'), KeyModifiers::CONTROL);
    let rows = common::live_rows(&mut app)?;
    assert!(rows.iter().any(|row| row.trim() == "› hello"), "{rows:#?}");
    key(&mut app, &tx, KeyCode::Enter);
    assert_eq!(app.composer_text(), "a hello");
    Ok(())
}

/// Dies with a coding agent's prompt rewritten under the user: `::check::` and `10:100:` became
/// emoji. Only a whole `:name:` token typed closed in prose turns into its emoji.
#[test]
fn a_typed_shortcode_becomes_emoji_and_code_keeps_its_colons() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    for (typed, kept) in [
        ("ship it :rocket:", "ship it 🚀"),
        ("nice :ok_hand:", "nice 👌"),
        (
            "call yi_tui::check::run and std::x::y",
            "call yi_tui::check::run and std::x::y",
        ),
        ("at 10:100: ok", "at 10:100: ok"),
        ("`a :joy:`", "`a :joy:`"),
        ("http://h/:joy:", "http://h/:joy:"),
    ] {
        let mut app = app_in("/tmp", assist(&[], false));
        type_text(&mut app, &tx, typed);
        assert_eq!(app.composer_text(), kept, "{typed}");
    }
    for (text, row, col) in [("```\nx :joy:", 1, 7), ("<b>x :joy: y</b>", 0, 10)] {
        assert_eq!(shortcode_before(text, row, col), None, "{text}");
    }
    assert!(shortcode_before("x :joy:", 0, 7).is_some());
    let mut pasted = app_in("/tmp", assist(&[], false));
    paste(&mut pasted, &tx, "a :joy: b");
    assert_eq!(
        pasted.composer_text(),
        "a :joy: b",
        "a paste is taken as written"
    );
}

/// Dies with a completion splicing the wrong place: the first whitespace word equal to the token
/// was replaced, with single spaces assumed, so `fix  @ma` lost a space and a repeated token
/// changed its first copy.
#[test]
fn a_file_row_replaces_the_token_at_the_cursor() -> TestResult {
    let dir = Scratch::new("yi-assist-files")?;
    std::fs::write(dir.join("main.rs"), "")?;
    let at = dir.display().to_string();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    for (typed, want) in [
        ("fix  @ma", "fix  main.rs "),
        ("  @ma", "  main.rs "),
        ("@ma and @ma", "@ma and main.rs "),
    ] {
        let mut app = app_in(&at, assist(&[], false));
        type_text(&mut app, &tx, typed);
        key(&mut app, &tx, KeyCode::Tab);
        assert_eq!(app.composer_text(), want, "{typed}");
    }
    Ok(())
}

/// Dies with `@newfile` finding nothing: the folder was walked once per process, so a file the
/// agent wrote after the first `@` list never listed. A token's later keys reuse its one walk,
/// so a query that matches nothing walks no folder per key.
#[test]
fn a_file_written_after_one_list_lists_in_the_next() -> TestResult {
    let dir = Scratch::new("yi-assist-fresh")?;
    std::fs::write(dir.join("old.rs"), "")?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in(&dir.display().to_string(), assist(&[], false));
    type_text(&mut app, &tx, "@");
    let rows = common::live_rows(&mut app)?;
    assert!(rows.iter().any(|row| row.contains("old.rs")), "{rows:#?}");
    key(&mut app, &tx, KeyCode::Backspace);
    std::fs::write(dir.join("new.rs"), "")?;
    type_text(&mut app, &tx, "@");
    let rows = common::live_rows(&mut app)?;
    assert!(rows.iter().any(|row| row.contains("new.rs")), "{rows:#?}");
    type_text(&mut app, &tx, "zz");
    std::fs::write(dir.join("zzz.rs"), "")?;
    type_text(&mut app, &tx, "z");
    assert!(
        !app.bottom_open(),
        "the token's keys walked the folder again"
    );
    type_text(&mut app, &tx, " @zzz");
    let rows = common::live_rows(&mut app)?;
    assert!(rows.iter().any(|row| row.contains("zzz.rs")), "{rows:#?}");
    Ok(())
}

/// Dies with an accepted row split by the next key: Tab on a row with the cursor inside its
/// token put the cursor before the row's trailing space.
#[test]
fn a_row_taken_mid_token_leaves_the_cursor_after_it() -> TestResult {
    let dir = Scratch::new("yi-assist-mid")?;
    std::fs::write(dir.join("main.rs"), "")?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in(&dir.display().to_string(), assist(&[], false));
    type_text(&mut app, &tx, "fix @ma");
    key(&mut app, &tx, KeyCode::Left);
    key(&mut app, &tx, KeyCode::Tab);
    type_text(&mut app, &tx, "x");
    assert_eq!(app.composer_text(), "fix main.rs x");
    Ok(())
}

/// Dies with `:ro` offering nothing: the emoji rows are the list's own source, and Tab takes
/// the highlighted one.
#[test]
fn a_typed_colon_lists_emoji_and_tab_takes_one() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&[], false));
    type_text(&mut app, &tx, "go :rock");
    let rows = common::live_rows(&mut app)?;
    assert!(
        rows.iter().any(|row| row.contains(":rocket: 🚀")),
        "{rows:#?}"
    );
    key(&mut app, &tx, KeyCode::Tab);
    assert_eq!(app.composer_text(), "go 🚀");
    Ok(())
}

/// Dies with a settings row doing nothing: each `tui` key reaches the assist it names, and an
/// unset key keeps its default.
#[test]
fn each_tui_key_reaches_the_assist_settings() {
    use yi_types::config::{CompleteEngine, TuiConfig};
    let set = TuiConfig {
        typos: Some(false),
        complete: Some(CompleteEngine::Ngram),
        autocorrect: Some(true),
        ..TuiConfig::default()
    };
    let want = AssistSettings {
        typos: false,
        complete: CompleteEngine::Ngram,
        autocorrect: true,
    };
    assert_eq!(AssistSettings::from_tui(Some(&set)), want);
    let unset = TuiConfig::default();
    assert_eq!(
        AssistSettings::from_tui(Some(&unset)),
        AssistSettings::DEFAULT
    );
    assert_eq!(AssistSettings::from_tui(None), AssistSettings::DEFAULT);
}

/// Dies with a 100 Hz wake loop behind a checker that cannot answer, or spelling going quiet
/// with no word: a dead checker is named once, and neither one keeps the loop awake.
#[test]
fn a_checker_that_cannot_answer_costs_no_wake_and_a_dead_one_says_so_once() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let still = Assist::new(
        AssistSettings::DEFAULT,
        Some(Box::new(Mute(true))),
        Arc::default(),
    );
    let mut app = app_in("/tmp", still);
    type_text(&mut app, &tx, "a helllo");
    press(&mut app, &tx, KeyCode::Char('.'), KeyModifiers::CONTROL);
    assert_eq!(app.assist_wake(), std::time::Duration::MAX);
    let dead = Assist::new(
        AssistSettings::DEFAULT,
        Some(Box::new(Mute(false))),
        Arc::default(),
    );
    let mut app = app_in("/tmp", dead);
    type_text(&mut app, &tx, "hi there");
    let rows = common::live_rows(&mut app)?;
    let said = rows
        .iter()
        .filter(|row| row.contains("spelling marks off"))
        .count();
    assert_eq!(said, 1, "{rows:#?}");
    Ok(())
}

/// Dies with Up stuck on a recalled `/compact` or `@src` entry: recalling it opened a list, and
/// the next arrow moved the list instead of history.
#[test]
fn arrows_walk_history_through_recalled_slash_and_file_entries() -> TestResult {
    let dir = Scratch::new("yi-assist-history")?;
    std::fs::write(dir.join("src.rs"), "")?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut keymap = default_keymap();
    keymap.apply_overrides([("up", "history-prev"), ("down", "history-next")])?;
    let options = TuiOptions {
        cwd: dir.display().to_string(),
        ..common::options()
    };
    let mut app = App::new(options, Theme::new(ColorTier::TrueColor, true), keymap, 80);
    app.set_assist(assist(&[], false));
    for entry in ["/compact", "ask @src"] {
        paste(&mut app, &tx, entry);
        key(&mut app, &tx, KeyCode::Enter);
    }
    for want in ["ask @src", "/compact"] {
        key(&mut app, &tx, KeyCode::Up);
        assert_eq!(app.composer_text(), want);
        assert!(!app.bottom_open(), "{want}: a recalled entry opened a list");
    }
    key(&mut app, &tx, KeyCode::Down);
    assert_eq!(app.composer_text(), "ask @src");
    Ok(())
}

/// Dies with a skill named like a verb taking the verb over: `/quit` became a prompt to read
/// that skill. Skills list under `$`, and every `/` row is a built-in.
#[test]
fn a_skill_named_like_a_verb_lists_under_dollar_not_slash() -> TestResult {
    let dir = Scratch::new("yi-assist-skills")?;
    let skill = dir.join(".yi/skills/quit");
    std::fs::create_dir_all(&skill)?;
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: quit\ndescription: a skill that quits\n---\nbody\n",
    )?;
    let at = dir.display().to_string();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut slash = app_in(&at, assist(&[], false));
    type_text(&mut slash, &tx, "/qui");
    let rows = common::live_rows(&mut slash)?;
    assert!(
        rows.iter().any(|row| row.contains("leave the session")),
        "{rows:#?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("a skill that quits")),
        "{rows:#?}"
    );
    let mut dollar = app_in(&at, assist(&[], false));
    type_text(&mut dollar, &tx, "$qu");
    key(&mut dollar, &tx, KeyCode::Tab);
    assert_eq!(dollar.composer_text(), "$quit ");
    Ok(())
}

/// Dies with JSON keys offered as words (`timestamp`, `customType`) or with no words at all from
/// the per-folder store. The scrubber masked every entry id, so the copy gets them back unique.
#[test]
fn the_word_list_reads_user_text_from_the_per_folder_store() -> TestResult {
    let dir = Scratch::new("yi-assist-words")?;
    let folder = dir.join("--repo--");
    std::fs::create_dir_all(&folder)?;
    let recorded = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sessions/01a0648f.jsonl");
    let scrubbed = std::fs::read_to_string(recorded)?;
    let lines = scrubbed
        .lines()
        .enumerate()
        .map(|(n, line)| line.replacen("\"id\":\"[MASKED]\"", &format!("\"id\":\"e{n}\""), 1));
    let restored: String = lines.map(|line| line + "\n").collect();
    std::fs::write(folder.join("2026-01-01T00-00-00_01a0648f.jsonl"), restored)?;
    let words = Words::from_sessions(&dir);
    assert_eq!(words.suffix("avail").as_deref(), Some("able"));
    assert_eq!(words.suffix("ipyt").as_deref(), Some("hon"));
    for key in ["timest", "customt", "creat"] {
        assert_eq!(words.suffix(key), None, "{key}: a JSON key was learned");
    }
    assert_eq!(
        Words::from_sessions(&dir.join("missing")).suffix("av"),
        None
    );
    Ok(())
}

/// Dies with the mark drawn as a plain red underline: the cell crossterm actually writes for the
/// spelling style must carry the curl, an ordinary underline stays straight, and a terminal
/// without true color gets a plain underline and no `58` it may misread.
#[test]
fn the_spelling_mark_reaches_the_terminal_as_a_curl() -> TestResult {
    use ratatui::backend::{Backend, CrosstermBackend};
    let draw_on = |style: Style, tier: ColorTier| -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = Vec::new();
        {
            let mut backend = CrosstermBackend::new(yi_tui::term::Squiggle::new(&mut out, tier));
            let mut cell = ratatui::buffer::Cell::default();
            cell.set_symbol("x").set_style(style);
            backend.draw(std::iter::once((0, 0, &cell)))?;
            Backend::flush(&mut backend)?;
        }
        Ok(out)
    };
    let draw = |style: Style| draw_on(style, ColorTier::TrueColor);
    let curls = |bytes: &[u8]| bytes.windows(6).filter(|w| *w == b"\x1b[4:3m").count();
    let spelled = draw(yi_tui::assist::spell_style(ratatui::style::Color::Rgb(
        255, 95, 95,
    )))?;
    assert_eq!(
        curls(&spelled),
        1,
        "{:?}",
        String::from_utf8_lossy(&spelled)
    );
    let link = draw(Style::default().add_modifier(Modifier::UNDERLINED))?;
    assert_eq!(curls(&link), 0, "{:?}", String::from_utf8_lossy(&link));
    let red = ratatui::style::Color::Rgb(255, 95, 95);
    for tier in [ColorTier::Ansi256, ColorTier::Ansi16] {
        let plain = draw_on(yi_tui::assist::spell_style(red), tier)?;
        let text = String::from_utf8_lossy(&plain);
        let colored = text.contains("[58") || text.contains("[59");
        assert!(curls(&plain) == 0 && !colored, "{tier:?}: {text:?}");
        assert!(text.contains("\x1b[4m"), "{text:?}");
    }
    Ok(())
}

fn assist_hits(app: &mut App, area: Rect) -> Vec<(Rect, yi_tui::assist::AssistHit)> {
    let mut buffer = Buffer::empty(area);
    let mut scroll = 0;
    let _ = yi_tui::render::paint_pane(app, None, &mut buffer, area, &mut scroll);
    app.take_assist_hits()
}

/// A click on a drawn completion row takes that row, as Tab would, and the next repaint drops
/// the old hit targets once the list closes.
#[test]
fn a_click_takes_a_completion_row_and_a_repaint_clears_its_hits() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&[], false));
    type_text(&mut app, &tx, "/");
    let area = Rect::new(0, 0, 80, 24);
    let hits = assist_hits(&mut app, area);
    assert_eq!(hits.len(), 10, "the slash list draws ten selectable rows");
    assert!(hits.iter().all(|(rect, _)| rect.width == area.width));
    assert!(hits.iter().all(|(rect, _)| rect.height == 1));
    let stale = hits[1].1.clone();
    assert!(app.click_assist(&stale), "the drawn row accepts a click");
    assert_eq!(app.composer_text(), "/undo ");
    assert!(
        assist_hits(&mut app, area).is_empty(),
        "a repaint after the list closed kept hit targets"
    );
    assert!(!app.click_assist(&stale), "a closed list accepted a click");
    assert_eq!(app.composer_text(), "/undo ");
    Ok(())
}

/// The screen cap scrolls the list, so a hit must carry the row's place in the offer rather than
/// its place among the rows that happen to be visible.
#[test]
fn a_hit_on_a_scrolled_completion_list_keeps_its_row_index() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&[], false));
    type_text(&mut app, &tx, "/");
    for _ in 0..7 {
        press(&mut app, &tx, KeyCode::Down, KeyModifiers::NONE);
    }
    let area = Rect::new(0, 0, 80, 6);
    let hits = assist_hits(&mut app, area);
    assert_eq!(
        hits.iter().map(|(_, hit)| hit.index).collect::<Vec<_>>(),
        vec![6, 7],
        "the cap shows rows 6 and 7"
    );
    assert!(app.click_assist(&hits[1].1), "the visible row accepts");
    assert_eq!(app.composer_text(), "/plantree ");
    Ok(())
}

/// A hit painted over one editor state takes nothing once the user has typed since: the row it
/// names belongs to the old list, not the one on screen now.
#[test]
fn a_click_from_before_an_edit_takes_nothing() -> TestResult {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = app_in("/tmp", assist(&[], false));
    type_text(&mut app, &tx, "/");
    let area = Rect::new(0, 0, 80, 24);
    let hits = assist_hits(&mut app, area);
    let stale = hits[1].1.clone();
    type_text(&mut app, &tx, "u");
    assert_eq!(app.composer_text(), "/u");
    assert!(
        !app.click_assist(&stale),
        "a hit from before the edit still took a row"
    );
    assert_eq!(app.composer_text(), "/u", "the stale hit changed the draft");
    Ok(())
}
