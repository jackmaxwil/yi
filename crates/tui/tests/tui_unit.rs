use crate::common;
use crate::tool_cell_support::{rendered, tool_cell};

use std::error::Error;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme, detect_dark, detect_tier, name_accent};
use yi_tui::composer::Composer;
use yi_tui::frame::FrameScheduler;
use yi_tui::keymap::{Action, EvalContext, KeyCodeValue, KeyInput, SingleKey, default_keymap};
use yi_tui::status::StatusInput;
use yi_tui::tree::{TreeFilter, TreeResult, TreeView};
use yi_tui::wrap::wrap_line;

use crate::scratch;
use scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn test_app() -> yi_tui::app::App {
    common::app()
}

fn flat(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// A URL that fits a row moves to it whole; one wider than the row splits at the width, since
/// ratatui clips an overflowing row and the terminal would see it cut short anyway.
#[test]
fn wrap_keeps_a_url_whole_when_it_fits_and_splits_it_at_the_width() -> TestResult {
    let line = Line::from(Span::raw("see https://example.com/a/b here"));
    let joined: Vec<String> = wrap_line(&line, 24, "").iter().map(flat).collect();
    let trimmed: Vec<&str> = joined.iter().map(|l| l.trim_end()).collect();
    assert_eq!(trimmed, ["see", "https://example.com/a/b", "here"]);
    let url = "https://example.com/a/very/long/path/that/exceeds/the/width";
    let line = Line::from(Span::raw(format!("see {url} here")));
    let joined: Vec<String> = wrap_line(&line, 20, "").iter().map(flat).collect();
    assert!(
        joined.iter().all(|l| l.chars().count() <= 20) && joined.concat().contains(url),
        "no row passes the width and nothing is lost: {joined:?}"
    );
    Ok(())
}

#[test]
fn wrap_splits_plain_overlong_tokens_and_indents_continuations() -> TestResult {
    let line = Line::from(Span::raw(format!("{} tail", "x".repeat(30))));
    let wrapped = wrap_line(&line, 10, "  ");
    assert!(wrapped.len() > 2);
    for continuation in wrapped.iter().skip(1) {
        assert!(
            flat(continuation).starts_with("  "),
            "continuation lines carry the indent"
        );
    }
    Ok(())
}

/// An indented token wider than any row left its indentation alone on a blank first row
/// (a notebook cell's line number sat beside nothing).
#[test]
fn wrap_starts_an_overlong_token_on_its_own_indented_row() -> TestResult {
    let line = Line::from(Span::raw(format!("    {}", "x".repeat(30))));
    let rows: Vec<String> = wrap_line(&line, 12, "").iter().map(flat).collect();
    assert_eq!(
        rows.first().map(String::as_str),
        Some("    xxxxxxxx"),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn wrap_is_unicode_width_aware() -> TestResult {
    let line = Line::from(Span::raw("汉字汉字汉字"));
    let wrapped = wrap_line(&line, 4, "");
    assert!(
        wrapped.len() >= 3,
        "double-width chars wrap by cells, not chars: {wrapped:?}"
    );
    Ok(())
}

#[test]
fn keymap_round_trips_and_overrides() -> TestResult {
    let mut map = default_keymap();
    map.apply_overrides(vec![("ctrl-x", "abort")])?;
    let key = KeyInput::parse("ctrl-x")?;
    assert_eq!(key.to_string(), "ctrl-x");
    let resolved = map.resolve(&key, &EvalContext::default());
    assert_eq!(resolved, Some(Action::Abort));
    assert!(
        map.apply_overrides(vec![("ctrl-x", "no-such-action")])
            .is_err()
    );
    Ok(())
}

/// Dies with a space-separated binding accepted and never fired: nothing resolved a chord, so
/// `ctrl-x ctrl-e` sat in the map doing nothing and the config said it was bound.
#[test]
fn a_chord_in_the_keys_config_is_refused_naming_it() -> TestResult {
    let mut map = default_keymap();
    let refused = map
        .apply_overrides(vec![("ctrl-x ctrl-e", "external-editor")])
        .err()
        .ok_or("the chord was accepted")?;
    assert!(refused.contains("ctrl-x ctrl-e"), "{refused}");
    Ok(())
}

#[test]
fn paste_atoms_collapse_and_expand_exactly() -> TestResult {
    let mut composer = Composer::default();
    let body = (0..30)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    composer.handle_paste(&body);
    let marker_text = composer.text();
    assert!(
        marker_text.contains("[Paste #1, +30 lines]"),
        "a >10-line paste collapses to a marker: {marker_text}"
    );
    let submitted = composer.take_submission().ok_or("submission missing")?;
    assert!(
        submitted.contains(&body),
        "submit expands the marker back to the exact pasted content"
    );
    Ok(())
}

#[test]
fn paste_expansion_is_single_pass_and_longest_label_first() -> TestResult {
    let mut composer = Composer::default();
    for _ in 0..11 {
        composer.handle_paste(&"a\n".repeat(11));
    }
    let text = composer.text();
    assert!(text.contains("[Paste #11, +12 lines]"));
    let expanded = composer.expand_markers("[Paste #11, +12 lines] [Paste #1, +12 lines]");
    assert!(
        !expanded.contains("[Paste #"),
        "#1 must not shadow #11: {expanded}"
    );
    Ok(())
}

/// Dies with a paste rewritten before the model reads it: the tab became three spaces and the
/// escape was dropped, so a Makefile recipe or a terminal capture reached the prompt as other text.
#[test]
fn a_paste_is_kept_byte_for_byte_but_for_its_carriage_returns() -> TestResult {
    let mut composer = Composer::default();
    composer.handle_paste("all:\r\n\tcc -o app\x1b[31m main.c\r\t./app\x07");
    assert_eq!(
        composer.take_submission().as_deref(),
        Some("all:\n\tcc -o app\x1b[31m main.c\n\t./app\x07")
    );
    Ok(())
}

fn composer_with_history(entries: &[&str]) -> Composer {
    let mut composer = Composer::default();
    for entry in entries {
        composer.set_text(entry);
        let _ = composer.take_submission();
    }
    composer
}

#[test]
fn reverse_search_does_not_preview_until_the_query_has_text() -> TestResult {
    let mut composer = composer_with_history(&["alpha", "beta"]);
    composer.set_text("draft");
    composer.begin_search();
    assert_eq!(composer.text(), "draft");
    assert_eq!(composer.search_title().as_deref(), Some("reverse-i-search"));
    Ok(())
}

#[test]
fn reverse_search_previews_the_newest_case_insensitive_hit() -> TestResult {
    let mut composer = composer_with_history(&["Alpha one", "beta"]);
    composer.set_text("draft");
    composer.begin_search();
    composer.handle_search_key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('a'),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    assert_eq!(composer.text(), "beta");
    composer.handle_search_key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('l'),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    assert_eq!(composer.text(), "Alpha one");
    assert_eq!(
        composer.search_title().as_deref(),
        Some("reverse-i-search: al")
    );
    Ok(())
}

#[test]
fn reverse_search_miss_and_escape_restore_the_draft() -> TestResult {
    let mut composer = composer_with_history(&["alpha"]);
    composer.set_text("draft");
    composer.begin_search();
    composer.handle_search_key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('z'),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    assert_eq!(composer.text(), "draft");
    assert_eq!(
        composer.search_title().as_deref(),
        Some("failing reverse-i-search: z")
    );
    assert!(composer.cancel_search());
    assert_eq!(composer.text(), "draft");
    assert!(!composer.search_active());
    Ok(())
}

#[test]
fn reverse_search_enter_accepts_without_submitting_and_skips_duplicate_text() -> TestResult {
    let mut composer = composer_with_history(&["alpha", "alphabet", "alpha"]);
    composer.set_text("draft");
    composer.begin_search();
    composer.handle_search_key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('a'),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    composer.handle_search_key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('l'),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    assert_eq!(composer.text(), "alpha");
    composer.search_older();
    assert_eq!(composer.text(), "alphabet");
    composer.search_older();
    assert_eq!(composer.text(), "alphabet");
    assert!(composer.accept_search());
    assert_eq!(composer.text(), "alphabet");
    assert!(!composer.search_active());
    Ok(())
}

#[test]
fn keymap_binds_ctrl_r_to_history_search() -> TestResult {
    let key = KeyInput::parse("ctrl-r")?;
    assert_eq!(
        default_keymap().resolve(&key, &EvalContext::default()),
        Some(Action::HistorySearch)
    );
    Ok(())
}

#[test]
fn frame_scheduler_honors_floor_and_ceiling() -> TestResult {
    use std::time::{Duration, Instant};
    let mut scheduler = FrameScheduler::default();
    let t0 = Instant::now();
    scheduler.request();
    assert!(scheduler.should_draw(t0));
    scheduler.mark_drawn(t0, t0 + Duration::from_millis(50));
    scheduler.request();
    assert!(
        !scheduler.should_draw(t0 + Duration::from_millis(60)),
        "a 50 ms draw pushes the floor to start + 100 ms"
    );
    assert!(scheduler.should_draw(t0 + Duration::from_millis(101)));
    Ok(())
}

#[test]
fn hud_shows_the_checklist_count_without_a_goal() -> TestResult {
    let input = yi_tui::hud::HudInput {
        plan: Some(yi_tui::hud::PlanProgress {
            done: 1,
            total: 3,
            running: Some("rebase".to_owned()),
        }),
        live: true,
        ..yi_tui::hud::HudInput::default()
    };
    let lines = yi_tui::hud::render(&input, &theme());
    let text: String = lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.to_string()))
        .collect();
    assert!(text.contains("Plan 1/3 · now: rebase"), "{text}");
    Ok(())
}

#[test]
fn hud_shows_memory_saves_without_a_spine() -> TestResult {
    let input = yi_tui::hud::HudInput {
        memory: Some("saved 1".to_owned()),
        ..yi_tui::hud::HudInput::default()
    };
    let text: String = yi_tui::hud::render(&input, &theme())
        .iter()
        .flat_map(|line| line.spans.iter().map(|span| span.content.to_string()))
        .collect();
    assert!(text.contains("   Memory · saved 1"), "{text}");
    assert!(!text.contains('├') && !text.contains('└'), "{text}");
    Ok(())
}

#[test]
fn hud_empty_input_renders_nothing() -> TestResult {
    let lines = yi_tui::hud::render(&yi_tui::hud::HudInput::default(), &theme());
    assert!(lines.is_empty());
    Ok(())
}

#[test]
fn status_cascade_keeps_path_and_model_when_narrow() -> TestResult {
    let input = StatusInput {
        model: "faux-1".to_owned(),
        cwd: "/very/long/path/to/somewhere/deep/project".to_owned(),
        cost: Some("$1.23".to_owned()),
        session_name: "a-quite-long-session-name".to_owned(),
        subagents: 2,
        context_used: 50_000,
        context_window: 128_000,
        ..StatusInput::default()
    };
    let row = yi_tui::status::render(&input, 40, &theme());
    let text = flat(&row);
    assert!(text.contains("faux-1"), "model survives: {text}");
    assert!(text.contains("…"), "path shrank by middle-ellipsis: {text}");
    Ok(())
}

/// Incident: `@branch` was appended after the cwd had been shrunk, so a long worktree path
/// plus a long branch held a 60-column segment the cascade kept while it evicted the model.
#[test]
fn status_keeps_the_model_under_a_long_path_and_branch() -> TestResult {
    let input = StatusInput {
        model: "faux-1".to_owned(),
        cwd: "/Users/someone/Development/yi/.claude/worktrees/feature-4567".to_owned(),
        branch: Some("claude/decoupled-deceleration-text-streaming-466ff9".to_owned()),
        session_name: "01a06f8d".to_owned(),
        context_used: 0,
        context_window: 128_000,
        ..StatusInput::default()
    };
    assert_eq!(input.cwd.chars().count(), 60);
    assert_eq!(input.branch.as_deref().map(str::len), Some(51));
    let text = flat(&yi_tui::status::render(&input, 100, &theme()));
    assert!(text.contains("faux-1"), "model survives: {text}");
    assert!(text.contains("⎇ …"), "branch shrinks from the left: {text}");
    assert!(text.contains("01a06f8d"), "session id survives: {text}");
    Ok(())
}

/// Dies with rows wider than their width: the fit counted neither the 2-cell name tile nor
/// the effort spans, so the terminal cut the session name mid-word. Every width fits, and a
/// field once dropped stays dropped at every narrower width, in one order.
#[test]
fn the_status_row_fits_its_width_and_drops_whole_fields_in_one_order() {
    let input = StatusInput {
        model: "claude-opus-5".to_owned(),
        provider: Some("openrouter".to_owned()),
        thinking: Some("high".to_owned()),
        mode: Some("verbose".to_owned()),
        cwd: "/Users/someone/Development/yi".to_owned(),
        branch: Some("jack/h3-status-row".to_owned()),
        landing: Some("PR #962 ●●".to_owned()),
        cost: Some("≥$17.03".to_owned()),
        cache: Some("0% cached".to_owned()),
        session_name: "dogfood".to_owned(),
        subagents: 2,
        context_used: 154_491,
        context_window: 1_000_000,
        ..StatusInput::default()
    };
    let order = [
        "0% cached",
        "PR #962",
        "👥 2",
        "◉ verbose",
        "via openrouter",
        "⎇",
        "dogfood",
        "◉ high",
        "15% / 1M",
        "≥$17.03",
    ];
    let left = [
        "claude-opus-5",
        "via openrouter",
        "◉ high",
        "◉ verbose",
        "⎇",
        "PR #962",
    ];
    let right = ["👥 2", "≥$17.03", "0% cached", "15% / 1M", "dogfood"];
    for width in 20..=260 {
        let row = yi_tui::status::render(&input, width, &theme());
        let text = flat(&row);
        assert!(
            row.width() < width,
            "{width}: {} cells: {text}",
            row.width()
        );
        let shown: Vec<bool> = order.iter().map(|field| text.contains(field)).collect();
        let first = shown.iter().position(|&on| on).unwrap_or(order.len());
        assert!(
            shown.iter().skip(first).all(|&on| on),
            "{width}: a field came back after a later one was cut: {text}"
        );
        assert!(text.contains("claude-opus-5"), "{width}: {text}");
        for group in [&left[..], &right[..]] {
            let at: Vec<usize> = group.iter().filter_map(|field| text.find(field)).collect();
            assert!(at.is_sorted(), "{width}: out of screen order: {text}");
        }
        // The gap is the one unstyled run of blanks between the groups.
        let gap = row
            .spans
            .iter()
            .find(|span| span.style == Style::default() && span.content.trim().is_empty())
            .map_or(0, |span| span.width());
        if right.iter().any(|field| text.contains(field)) {
            assert!(gap >= 4, "{width}: a gap of {gap} cells: {text}");
        }
    }
    let narrow = yi_tui::status::render(&input, 20, &theme());
    assert!(
        !flat(&narrow).contains('⎇'),
        "the place goes last: {}",
        flat(&narrow)
    );
}

/// A model wider than the row loses its tail at a cell boundary, marked, instead of running
/// off the edge where the terminal would cut it mid-glyph.
#[test]
fn a_model_wider_than_the_row_is_clipped_with_a_mark() {
    let input = StatusInput {
        model: "nemotron-3-nano-omni-30b-a3b-reasoning:free".to_owned(),
        cost: Some("$0.01".to_owned()),
        ..StatusInput::default()
    };
    for width in 8..=48 {
        let row = yi_tui::status::render(&input, width, &theme());
        let text = flat(&row);
        assert!(
            row.width() < width,
            "{width}: {} cells: {text}",
            row.width()
        );
        assert!(
            text.contains("nemotron") || text.contains('…'),
            "{width}: {text}"
        );
    }
    let wide = StatusInput {
        model: "模型模型模型模型模型模型".to_owned(),
        ..StatusInput::default()
    };
    let row = yi_tui::status::render(&wide, 16, &theme());
    assert!(row.width() < 16, "{}: {}", row.width(), flat(&row));
    assert!(flat(&row).contains("模…"), "{}", flat(&row));
}

/// `⚠️` is 1 + 0 cells a character at a time and 2 as a string; clipping by the character sum
/// left the row a cell over at every width the cut landed on one.
#[test]
fn a_model_with_emoji_presentation_is_clipped_by_drawn_width() {
    let input = StatusInput {
        model: "⚠️gpt-⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️⚠️-preview".to_owned(),
        ..StatusInput::default()
    };
    for width in 8..=40 {
        let row = yi_tui::status::render(&input, width, &theme());
        assert!(
            row.width() < width,
            "{width}: {} cells: {}",
            row.width(),
            flat(&row)
        );
        let text = flat(&row);
        assert!(
            text.contains("⚠️g") && (text.contains('…') || text.contains("-preview")),
            "{width}: the name keeps its head and marks the cut: {text}"
        );
    }
}

/// A lane session's row names the checkout's repo, not the pool's hash path.
#[test]
fn status_names_the_lane_instead_of_the_slot_path() -> TestResult {
    let input = StatusInput {
        model: "faux-1".to_owned(),
        cwd: "/Users/someone/.yi/lanes/897d6e9162485667/1".to_owned(),
        lane: Some("yi".to_owned()),
        branch: Some("yi/01a06f8d-1234".to_owned()),
        session_name: "01a06f8d".to_owned(),
        context_window: 128_000,
        ..StatusInput::default()
    };
    let text = flat(&yi_tui::status::render(&input, 120, &theme()));
    assert!(text.contains("worktree yi "), "{text}");
    assert!(
        !text.contains("⎇ lane"),
        "the lane slot suffix is gone: {text}"
    );
    assert!(
        !text.contains("897d6e9162485667"),
        "the hash stays off the row: {text}"
    );
    assert!(
        text.contains("⎇ yi/01a06f8d-1234"),
        "the lane's branch is named beside the repo: {text}"
    );
    Ok(())
}

/// Dies with a bare place, branch, or session value, and with UUID timestamps mistaken for ids.
#[test]
fn status_labels_the_worktree_branch_and_session_and_keeps_a_lane_branch_head() -> TestResult {
    let input = StatusInput {
        model: "faux-1".to_owned(),
        lane: Some("yi".to_owned()),
        branch: Some("yi/01a1b3a9-7dac-af6b-a6081b9c1059".to_owned()),
        session_name: "01a1b3a9-7dac-af6b-a6081b9c1059".to_owned(),
        context_window: 1_000_000,
        ..StatusInput::default()
    };
    let wide = flat(&yi_tui::status::render(&input, 160, &theme()));
    for needle in ["worktree yi ", "branch ⎇ yi/01a1b3a", "session 1b9c1059"] {
        assert!(wide.contains(needle), "{needle:?} missing: {wide}");
    }
    let other = StatusInput {
        branch: Some("yi/01a1b3a9-7dac-af6b-a6081b9c1060".to_owned()),
        session_name: "01a1b3a9-7dac-af6b-a6081b9c1060".to_owned(),
        ..input.clone()
    };
    let other = flat(&yi_tui::status::render(&other, 160, &theme()));
    assert!(other.contains("1b9c1060"), "{other}");
    assert!(!other.contains("1b9c1059"), "{other}");
    let narrow = flat(&yi_tui::status::render(&input, 60, &theme()));
    assert!(narrow.contains("worktree yi"), "{narrow}");
    let identity = flat(&yi_tui::status::render(&input, 80, &theme()));
    for needle in ["session", "1b9c1059"] {
        assert!(identity.contains(needle), "{needle:?} missing: {identity}");
    }
    assert!(
        !identity.contains("branch"),
        "branch outlasts identity: {identity}"
    );
    let directory = StatusInput {
        cwd: "/tmp/w".to_owned(),
        session_name: "01a1b3a9-7dac-af6b-a6081b9c1059".to_owned(),
        ..StatusInput::default()
    };
    let directory = flat(&yi_tui::status::render(&directory, 40, &theme()));
    assert!(directory.contains("dir /tmp/w"), "{directory}");
    Ok(())
}

/// A landing older than the poll period carries its age; a fresh one does not.
#[test]
fn landing_segment_ages_once_the_poll_may_have_stopped() {
    use yi_types::lane::{JobState, Landing, LandingJob, PrNumber};
    let landing = Landing::Open {
        pr: PrNumber(191),
        jobs: vec![LandingJob {
            name: "lint".to_owned(),
            state: JobState::Green,
        }],
        behind: 4,
    };
    let fresh = yi_tui::status::landing_segment(&landing, Some(std::time::Duration::from_secs(10)));
    assert_eq!(fresh.as_deref(), Some("PR #191 ● · main +4"));
    let old =
        yi_tui::status::landing_segment(&landing, Some(std::time::Duration::from_secs(3 * 3600)));
    assert_eq!(old.as_deref(), Some("PR #191 ● · main +4 · 3 h ago"));
    assert_eq!(
        yi_tui::status::landing_segment(&Landing::Unlanded, None),
        None
    );
}

#[test]
fn status_context_segment_is_compact() -> TestResult {
    let input = StatusInput {
        model: "m".to_owned(),
        cwd: "/p".to_owned(),
        session_name: "s".to_owned(),
        context_used: 64_000,
        context_window: 128_000,
        ..StatusInput::default()
    };
    let row = yi_tui::status::render(&input, 80, &theme());
    let text = flat(&row);
    assert!(
        text.contains("50% / 128K"),
        "compact context segment: {text}"
    );
    let wide = StatusInput {
        context_window: 1_048_576,
        ..input
    };
    let text = flat(&yi_tui::status::render(&wide, 80, &theme()));
    assert!(
        text.contains("6.1% / 1M"),
        "megatoken windows collapse to 1M, and a light load keeps its decimal: {text}"
    );
    assert!(!text.contains('┃'), "the gauge bar is gone: {text}");
    Ok(())
}

/// The meter's hue is the only warning of a window running out: calm below 60%, a warning
/// from 60%, an alarm from 85%; a focused child's row keeps its one dim colour instead.
#[test]
fn the_context_meter_changes_hue_as_the_window_fills() {
    let theme = theme();
    let meter_hue = |used: u64, focused: Option<&str>| {
        let input = StatusInput {
            model: "m".to_owned(),
            context_used: used,
            context_window: 1000,
            focused_child: focused.map(str::to_owned),
            ..StatusInput::default()
        };
        let row = yi_tui::status::render(&input, 80, &theme);
        row.spans
            .iter()
            .find(|span| span.content.contains("% / 1K"))
            .and_then(|span| span.style.fg)
    };
    assert_eq!(meter_hue(599, None), Some(theme.accent));
    assert_eq!(meter_hue(600, None), Some(theme.warning));
    assert_eq!(meter_hue(849, None), Some(theme.warning));
    assert_eq!(meter_hue(850, None), Some(theme.error));
    assert_eq!(meter_hue(850, Some("reader")), Some(theme.dim));
}

/// Dies with the old one-colour row: every role takes its own hue, and a focused child's row
/// goes one dim colour so it reads as borrowed.
#[test]
fn each_role_in_the_row_has_its_own_hue() {
    let theme = theme();
    let input = StatusInput {
        model: "m".to_owned(),
        mode: Some("verbose".to_owned()),
        cwd: "/p".to_owned(),
        branch: Some("main".to_owned()),
        landing: Some("PR #7 ●".to_owned()),
        cost: Some("$0.12".to_owned()),
        cache: Some("80% cached".to_owned()),
        subagents: 2,
        ..StatusInput::default()
    };
    let hue_of = |input: &StatusInput, text: &str| {
        let row = yi_tui::status::render(input, 120, &theme);
        row.spans
            .iter()
            .find(|span| span.content.contains(text))
            .and_then(|span| span.style.fg)
    };
    for (text, color) in [
        ("◉ verbose", theme.blue5),
        ("/p", theme.cyan),
        ("⎇ main", theme.orange),
        ("PR #7", theme.purple),
        ("👥 2", theme.magenta),
        ("$0.12", theme.success),
        ("80% cached", theme.teal),
    ] {
        assert_eq!(hue_of(&input, text), Some(color), "{text}");
        let borrowed = StatusInput {
            focused_child: Some("reader".to_owned()),
            ..input.clone()
        };
        assert_eq!(hue_of(&borrowed, text), Some(theme.dim), "{text} focused");
    }
}

#[test]
fn the_branch_carries_its_changed_path_count_only_when_there_is_one() {
    let theme = theme();
    let row = |dirty: u32| {
        let input = StatusInput {
            model: "m".to_owned(),
            cwd: "/p".to_owned(),
            branch: Some("main".to_owned()),
            dirty,
            ..StatusInput::default()
        };
        flat(&yi_tui::status::render(&input, 80, &theme))
    };
    assert!(row(2).contains("⎇ main +2"), "{}", row(2));
    assert!(row(0).contains("⎇ main "), "{}", row(0));
    assert!(!row(0).contains('+'), "{}", row(0));
}

/// Dies with a title row a cell wider or narrower than the box's top border, which breaks the
/// corner: the rule row is exactly its width at every width, and still keeps the model.
#[test]
fn the_rule_row_fills_its_width_exactly_and_keeps_the_model() {
    let theme = theme();
    let input = StatusInput {
        model: "claude-opus-5".to_owned(),
        thinking: Some("high".to_owned()),
        cwd: "/Users/someone/Development/yi".to_owned(),
        branch: Some("jack/h3-status-row".to_owned()),
        dirty: 3,
        cost: Some("$1.20".to_owned()),
        session_name: "dogfood".to_owned(),
        context_used: 154_491,
        context_window: 1_000_000,
        ..StatusInput::default()
    };
    for width in 16..=200 {
        let row = yi_tui::status::render_rule(&input, width, &theme, Style::default());
        let text = flat(&row);
        assert_eq!(row.width(), width, "{width}: {text}");
        assert!(text.starts_with('─'), "{width}: {text}");
        assert!(
            text.contains("claude-opus-5") || text.contains('…'),
            "{width}: {text}"
        );
    }
}

#[test]
fn a_streaming_table_keeps_its_header_on_a_normal_screen() -> TestResult {
    let source = "| crate | role |\n| --- | --- |\n| yi-types | shapes |\n| yi-loop | turns |\n| yi-ai | providers |\n| yi-session | transcripts |\n| yi-tools | tools |\n| yi-tui | screen |\n";
    let rendered = yi_tui::markdown::render(source, 60, &theme());
    assert!(rendered.len() > 6, "the table is taller than the old tail");
    let shown: Vec<String> = yi_tui::render::live_tail(rendered.clone(), 48)
        .iter()
        .map(flat)
        .collect();
    assert!(
        shown.iter().any(|line| line.contains("crate")),
        "a table that fits the screen streams whole: {shown:?}"
    );
    let cramped: Vec<String> = yi_tui::render::live_tail(rendered, 8)
        .iter()
        .map(flat)
        .collect();
    assert!(
        !cramped.iter().any(|line| line.contains("crate")),
        "and only a screen with no room drops its head: {cramped:?}"
    );
    Ok(())
}

/// Feed `full` through the streaming path in small deltas, the way a provider
/// delivers it, and hand back the app that rendered it.
fn streamed(full: &str) -> yi_tui::app::App {
    let mut app = streamed_open(full);
    app.reduce_agent(yi_types::event::AgentEvent::MessageEnd {
        message: yi_runtime::faux::faux_assistant_message(
            vec![yi_runtime::faux::faux_text(full)],
            yi_types::message::StopReason::Stop,
        ),
    });
    app
}

/// The same stream with the message still open, so only what streaming committed shows.
fn streamed_open(full: &str) -> yi_tui::app::App {
    let mut app = test_app();
    let assistant = |text: &str| {
        yi_runtime::faux::faux_assistant_message(
            vec![yi_runtime::faux::faux_text(text)],
            yi_types::message::StopReason::Stop,
        )
    };
    app.reduce_agent(yi_types::event::AgentEvent::AgentStart);
    let mut end = 8;
    while end < full.len() {
        while !full.is_char_boundary(end.min(full.len())) {
            end += 1;
        }
        let message = assistant(full.get(..end.min(full.len())).unwrap_or(full));
        app.reduce_agent(yi_types::event::AgentEvent::MessageUpdate {
            // A delta is a delta (D145): a test hands the reducer a whole message as `Done`.
            assistant_message_event: yi_types::event::AssistantMessageEvent::Done {
                reason: yi_types::message::StopReason::Stop,
                message,
            },
        });
        end += 17;
    }
    app
}

#[test]
fn a_reflow_repaint_bullets_the_message_not_every_paragraph() -> TestResult {
    let mut app = streamed("One paragraph.\n\nTwo paragraph.\n\nThree paragraph.\n");
    let live = app
        .take_commits()
        .iter()
        .map(flat)
        .filter(|line| line.trim_start().starts_with("\u{2022} "))
        .count();
    let reflowed = app
        .reflowed(200)
        .iter()
        .map(flat)
        .filter(|line| line.trim_start().starts_with("\u{2022} "))
        .count();
    assert_eq!(live, 1, "the live paint bullets the message once");
    assert_eq!(
        reflowed, live,
        "a resize repaint draws what the live paint drew"
    );
    Ok(())
}

#[test]
fn a_callout_line_does_not_also_take_the_bullet() -> TestResult {
    let mut app = streamed("> the premise, quoted\n\nAnd the prose after it.\n");
    let doubled: Vec<String> = app
        .take_commits()
        .iter()
        .map(flat)
        .filter(|line| line.contains('\u{2022}') && line.contains('\u{258c}'))
        .collect();
    assert!(
        doubled.is_empty(),
        "a callout is marked once, by its rail: {doubled:?}"
    );
    Ok(())
}

#[test]
fn the_status_bar_does_not_repeat_the_program_name() -> TestResult {
    let input = StatusInput {
        model: "deepseek/deepseek-v4".to_owned(),
        cwd: "/home/dev/yi".to_owned(),
        session_name: "01a03a5e".to_owned(),
        ..StatusInput::default()
    };
    let text = flat(&yi_tui::status::render(&input, 80, &theme()));
    let segments: Vec<&str> = text.split('\u{b7}').map(str::trim).collect();
    assert!(
        !segments.contains(&"yi"),
        "the terminal already says whose window this is: {segments:?}"
    );
    assert!(text.contains("deepseek/deepseek-v4"), "{text}");
    Ok(())
}

fn entry(id: &str, parent: Option<&str>, seq: u64, text: &str) -> yi_types::entry::Entry {
    yi_types::entry::Entry::Message {
        id: id.to_owned(),
        message: yi_types::message::AgentMessage::user_input(
            yi_types::message::UserContent::Text(text.to_owned()),
            0,
        ),
        terminate: None,
        parent_id: parent.map(str::to_owned),
        seq,
        timestamp: 0,
    }
}

#[test]
fn tree_flattens_branches_and_rewinds_to_selection() -> TestResult {
    let entries = vec![
        entry("a", None, 1, "root prompt"),
        entry("b", Some("a"), 2, "first follow-up"),
        entry("c", Some("a"), 3, "branched follow-up"),
    ];
    let mut view = TreeView::new(&entries, Some("c"), TreeFilter::Default, "");
    let lines = view.lines(80, &theme(), 10);
    let text: Vec<String> = lines.iter().map(flat).collect();
    assert!(text.iter().any(|l| l.contains("root prompt")));
    assert!(
        text.iter().any(|l| l.contains("├─")) && text.iter().any(|l| l.contains("└─")),
        "forked children get connectors: {text:?}"
    );
    let key = yi_tui::keymap::SingleKey::parse("enter")?;
    match view.handle_key(&key) {
        TreeResult::Rewind(id) => assert_eq!(id, "c", "enter rewinds to the selected entry"),
        _ => return Err("enter must produce a rewind".into()),
    }
    Ok(())
}

#[test]
fn color_detection_defaults_dark_and_names_are_stable() -> TestResult {
    assert!(detect_dark(None));
    assert!(!detect_dark(Some("0;15")));
    assert!(detect_dark(Some("15;0")));
    assert_eq!(detect_tier(Some("truecolor"), None), ColorTier::TrueColor);
    assert_eq!(
        detect_tier(None, Some("xterm-256color")),
        ColorTier::Ansi256
    );
    assert_eq!(name_accent("abc"), name_accent("abc"));
    Ok(())
}

/// A4: a bare fence still opens the rail, so its body has a header to hang off
/// instead of a rail starting mid-air. An indented block gets none: a stream
/// cuts it at a blank line and cannot reopen it, so a header would repaint.
#[test]
fn a_bare_fence_opens_the_rail_and_an_indented_block_does_not() -> TestResult {
    let theme = theme();
    for (source, expected) in [
        ("```\nplain body\n```", vec!["│", "│ plain body"]),
        ("    indented body\n", vec!["│ indented body"]),
    ] {
        let text: Vec<String> = yi_tui::markdown::render(source, 60, &theme)
            .iter()
            .map(flat)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(text, expected, "{source:?}");
    }
    Ok(())
}

#[test]
fn markdown_renders_fences_dim_and_headings_bold() -> TestResult {
    let theme = theme();
    let lines = yi_tui::markdown::render("# Title\n\n```rust\nlet x = 1;\n```", 60, &theme);
    let text: Vec<String> = lines.iter().map(flat).collect();
    assert!(text.iter().any(|l| l.contains("Title")));
    assert!(
        !text.iter().any(|l| l.contains("```")),
        "the author's fence markers are chrome, not content: {text:?}"
    );
    assert!(
        text.iter().any(|l| l.contains("│ rust")),
        "the rail carries the language instead: {text:?}"
    );
    assert!(
        text.iter().any(|l| l.contains("│ let x = 1;")),
        "fenced body hangs off the rail: {text:?}"
    );
    let title_line = lines
        .iter()
        .find(|l| flat(l).contains("Title"))
        .ok_or("missing title")?;
    assert!(
        title_line
            .spans
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD)),
        "headings render bold"
    );
    Ok(())
}

#[test]
fn fenced_code_body_reads_bright_while_the_rail_stays_dim() -> TestResult {
    for dark in [true, false] {
        let theme = Theme::new(ColorTier::TrueColor, dark);
        let lines = yi_tui::markdown::render("```rust\nlet x = 1;\n```", 60, &theme);
        let body = lines
            .iter()
            .find(|l| flat(l).contains("let x = 1;"))
            .ok_or("missing fenced body")?;
        let rail = body.spans.first().ok_or("missing rail span")?;
        assert_eq!(
            rail.style.fg,
            Some(theme.dim),
            "rail stays dim (dark={dark})"
        );
        let gap = body
            .spans
            .iter()
            .find(|s| s.content.contains('x'))
            .ok_or("missing untokenized span")?;
        assert_eq!(
            gap.style.fg,
            Some(theme.text),
            "code syntect leaves untokenized is the payload, not chrome (dark={dark})"
        );
        let keyword = body
            .spans
            .iter()
            .find(|s| s.content.contains("let"))
            .ok_or("missing keyword span")?;
        let want = theme.syntax_style(yi_tui::highlight::Token::Keyword).fg;
        assert_eq!(keyword.style.fg, want, "dark={dark}");
    }
    Ok(())
}

#[test]
fn thought_cells_are_labeled_and_dim_while_prose_stays_bright() -> TestResult {
    let theme = theme();
    let thought = yi_tui::cell::Cell::Thought {
        markdown: "weighing the options".to_owned(),
        took: None,
    };
    let lines = thought.lines(80, &theme, yi_tui::cell::TranscriptMode::Verbose, 0, "");
    let text: Vec<String> = lines.iter().map(flat).collect();
    assert!(
        text.iter().any(|l| l.contains("weighing the options"))
            && !text.iter().any(|l| l.contains('∴')),
        "reasoning is its own style, not a glyph: {text:?}"
    );
    assert!(
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .filter(|s| !s.content.trim().is_empty())
            .all(|s| s.style.add_modifier.contains(Modifier::ITALIC)),
        "reasoning body renders dim italic"
    );
    let prose = yi_tui::cell::Cell::Assistant {
        markdown: "the answer".to_owned(),
    };
    let lines = prose.lines(80, &theme, yi_tui::cell::TranscriptMode::Normal, 0, "");
    assert!(
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .filter(|s| s.content.contains("the answer"))
            .all(|s| !s.style.add_modifier.contains(Modifier::ITALIC)
                && s.style.fg == Some(ratatui::style::Color::Reset)),
        "prose stays bright terminal fg, never italic"
    );
    Ok(())
}

#[test]
fn markdown_tables_render_as_grids_not_raw_pipes() -> TestResult {
    let theme = theme();
    let source = "| Tool | Status |\n|---|---|\n| bash | ok |\n| grep | ok |";
    let lines = yi_tui::markdown::render(source, 60, &theme);
    let text: Vec<String> = lines.iter().map(flat).collect();
    assert!(
        text.iter()
            .any(|l| l.contains("Tool") && l.contains("Status")),
        "header row renders both columns: {text:?}"
    );
    assert!(
        text.iter().any(|l| l.starts_with('┌') && l.ends_with('┐')),
        "the table is boxed: {text:?}"
    );
    assert!(
        text.iter().any(|l| l.starts_with('├') && l.contains('┼')),
        "header rule has real junctions: {text:?}"
    );
    assert!(
        text.iter().any(|l| l.starts_with('└') && l.ends_with('┘')),
        "the box closes: {text:?}"
    );
    assert_eq!(
        text.iter().filter(|l| l.starts_with('├')).count(),
        2,
        "one rule under the header and one between the two body rows: {text:?}"
    );
    assert!(
        !text.iter().any(|l| l.contains("|---|")),
        "raw markdown pipes never leak: {text:?}"
    );
    Ok(())
}

#[test]
fn stable_stream_stops_at_blank_lines_outside_fences() -> TestResult {
    use yi_tui::markdown::stable_stream;
    let stream = stable_stream("para one\n\npara two streaming");
    assert_eq!(stream.cut, "para one\n\n".len());
    assert!(stream.reopen.is_none());
    assert_eq!(stable_stream("no boundary yet").cut, 0);
    // The blank is a cut only once the next line proves to start at column 0: an indented
    // one continues the item above it.
    assert_eq!(stable_stream("para one\n\n").cut, 0);
    assert_eq!(stable_stream("- item\n\n  more of it").cut, 0);
    Ok(())
}

/// P10: a top-level fence streams line by line — each completed code row is
/// stable, carries the fence's opening line for standalone rendering, and
/// the close releases the fence.
#[test]
fn stable_stream_commits_fence_interiors_line_by_line() -> TestResult {
    use yi_tui::markdown::stable_stream;
    let streaming = "```rust\nlet a = 1;\nlet b = ";
    let stream = stable_stream(streaming);
    assert_eq!(stream.cut, "```rust\nlet a = 1;\n".len());
    assert_eq!(stream.reopen.as_deref(), Some("```rust"));
    let closed = "```rust\nlet a = 1;\n```\n";
    let stream = stable_stream(closed);
    assert_eq!(stream.cut, closed.len());
    assert!(stream.reopen.is_none());
    // A fence in a list item commits line by line too, reopening under a stub of the item.
    let listed = "- item\n  ```\n  code\n";
    let stream = stable_stream(listed);
    assert_eq!(stream.cut, listed.len());
    assert_eq!(stream.reopen.as_deref(), Some("- x\n  ```"));
    Ok(())
}

/// P10: streaming a fenced block one line at a time must paint what the
/// whole message paints. The rail header belongs to the slice that opened the
/// block; a continuation slice reopens the fence without redrawing it.
#[test]
fn streamed_fence_paints_the_language_rail_once() -> TestResult {
    use yi_tui::markdown::{render, render_stream, stable_stream};
    let whole = "intro\n\n```rust\nlet a = 1;\nlet b = 2;\n```\n";
    let mut cut = 0;
    let mut reopen: Option<String> = None;
    let mut lang = None;
    let mut painted: Vec<String> = Vec::new();
    for end in 1..=whole.len() {
        let Some(source) = whole.get(..end) else {
            continue;
        };
        let stream = stable_stream(source);
        if stream.cut <= cut {
            continue;
        }
        let slice = source.get(cut..stream.cut).unwrap_or_default();
        let (text, continued) = match &reopen {
            Some(open) => (format!("{open}\n{slice}"), true),
            None => (slice.to_owned(), false),
        };
        let lines = render_stream(&text, 60, &theme(), continued, &mut lang);
        painted.extend(lines.iter().map(flat));
        (cut, reopen) = (stream.cut, stream.reopen);
    }
    // Blank separators are the caller's (commit_stable_prefix pushes one per
    // non-continuing slice), so the comparison is over the content rows.
    let batch: Vec<String> = render(whole, 60, &theme())
        .iter()
        .map(flat)
        .filter(|line| !line.is_empty())
        .collect();
    painted.retain(|line| !line.is_empty());
    assert_eq!(
        painted, batch,
        "streamed paint diverged from the batch paint"
    );
    assert_eq!(
        painted.iter().filter(|line| line.contains("rust")).count(),
        1,
        "the language rail is drawn once: {painted:?}"
    );
    Ok(())
}

/// A triple-quoted string spanning a commit seam stays one string: the parse
/// state rides the seam instead of the fence being re-lexed from its reopen.
#[test]
fn a_streamed_fence_keeps_string_colour_across_the_seam() -> TestResult {
    let whole = r#"```python
def f():
    s = """
    def not_real(x, y):
        return x + y
    """
    return s
```
"#;
    let mut app = streamed(whole);
    let committed = app.take_commits();
    let row = committed
        .iter()
        .find(|line| flat(line).contains("return x + y"))
        .ok_or("no committed row for the string body")?;
    let body: Vec<_> = row
        .spans
        .iter()
        .skip_while(|span| !span.content.contains("return"))
        .map(|span| (span.content.as_ref(), span.style.fg))
        .collect();
    let string_fg = theme().syntax_style(yi_tui::highlight::Token::Str).fg;
    assert_eq!(
        body,
        vec![("        return x + y", string_fg)],
        "the string body was re-lexed as code or lost its colour: {row:?}"
    );
    Ok(())
}

/// Fences are tracked by marker and run length: `~~~` closes only on `~~~`,
/// and a four-backtick fence swallows the ``` example inside it.
#[test]
fn stable_stream_matches_fence_markers_exactly() -> TestResult {
    use yi_tui::markdown::stable_stream;
    let tilde = "~~~\ncode\n~~~\nafter\n\n";
    let stream = stable_stream(tilde);
    assert_eq!(stream.cut, "~~~\ncode\n~~~\n".len());
    let nested = "````md\n```\ninner\n```\n";
    let stream = stable_stream(nested);
    assert_eq!(stream.cut, nested.len());
    assert_eq!(stream.reopen.as_deref(), Some("````md"));
    Ok(())
}

#[test]
fn advisory_tags_are_stripped_for_display() -> TestResult {
    let clean = yi_types::notice::strip_tags(
        "<advisory severity=\"note\" guidance=\"weigh\">pending bash call is irreversible.</advisory>",
    );
    assert_eq!(clean, "pending bash call is irreversible.");
    Ok(())
}

#[test]
fn status_path_truncates_from_the_left() -> TestResult {
    let input = StatusInput {
        model: "faux-1".to_owned(),
        cwd: "/Users/someone/Development/some/deep/project".to_owned(),
        session_name: "s".to_owned(),
        context_window: 128_000,
        ..StatusInput::default()
    };
    let row = yi_tui::status::render(&input, 60, &theme());
    let text = flat(&row);
    assert!(
        text.contains("project"),
        "the path tail (project dir) survives: {text}"
    );
    assert!(
        !text.contains("/Users/someone"),
        "the head is dropped: {text}"
    );
    Ok(())
}
#[test]
fn table_cells_keep_inline_code_and_leak_nothing() -> TestResult {
    let theme = theme();
    let source = "| Tool | Does |\n|---|---|\n| `read` | Reads `files` |\n| `bash` | Runs |";
    let lines = yi_tui::markdown::render(source, 60, &theme);
    let text: Vec<String> = lines.iter().map(flat).collect();
    assert!(
        text.iter()
            .any(|l| l.contains("read") && l.contains("Reads")),
        "code-formatted cells stay in their row: {text:?}"
    );
    assert!(
        !text
            .iter()
            .any(|l| l.contains("readbash") || l.contains("filesRuns")),
        "no concatenated leak after the table: {text:?}"
    );
    Ok(())
}

#[test]
fn streaming_commits_each_list_item_exactly_once() -> TestResult {
    let mut app = test_app();
    let full =
        "Tools:\n\n1. read — reads files\n\n2. edit — patches files\n\n3. bash — runs commands\n";
    let assistant = |text: &str| yi_types::message::AgentMessage::Assistant {
        content: vec![yi_types::message::Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }],
        api: String::new(),
        provider: String::new(),
        model: String::new(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: yi_types::message::Usage::zero(),
        stop_reason: yi_types::message::StopReason::Stop,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    };
    app.reduce_agent(yi_types::event::AgentEvent::AgentStart);
    for end in [10, 34, 60, full.len()] {
        let message = assistant(full.get(..end).unwrap_or(full));
        app.reduce_agent(yi_types::event::AgentEvent::MessageUpdate {
            // A delta is a delta (D145): a test hands the reducer a whole message as `Done`.
            assistant_message_event: yi_types::event::AssistantMessageEvent::Done {
                reason: yi_types::message::StopReason::Stop,
                message,
            },
        });
    }
    app.reduce_agent(yi_types::event::AgentEvent::MessageEnd {
        message: assistant(full),
    });
    let committed: Vec<String> = app
        .take_commits()
        .iter()
        .map(|l| {
            l.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let joined = committed.join("\n");
    for needle in [
        "read — reads files",
        "edit — patches files",
        "bash — runs commands",
    ] {
        assert_eq!(
            joined.matches(needle).count(),
            1,
            "each streamed item commits exactly once: {needle}\n{joined}"
        );
    }
    Ok(())
}

#[test]
fn wrapped_paragraph_continuation_is_not_indented() {
    let theme = Theme::new(ColorTier::TrueColor, true);
    let source = "I can also spin up sub-agents (rlm) to work on parts of a task in parallel, \
                  and I have a persistent Python kernel for scratch work.";
    let lines = yi_tui::markdown::render(source, 60, &theme);
    let texts: Vec<String> = lines
        .iter()
        .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
        .collect();
    let first = texts
        .first()
        .map_or(0, |t: &String| t.len() - t.trim_start().len());
    for (i, text) in texts.iter().enumerate().skip(1) {
        if text.trim().is_empty() {
            continue;
        }
        let lead = text.len() - text.trim_start().len();
        assert_eq!(
            lead, first,
            "continuation line {i} of a plain paragraph must align with its first line: {texts:?}"
        );
    }
}

#[test]
fn tree_panel_matches_the_reference_layout() -> TestResult {
    let entries = vec![
        entry("a", None, 1, "root prompt"),
        assistant_entry("r", Some("a"), 2, "root answer"),
        entry("b", Some("r"), 3, "follow-up"),
    ];
    let view = TreeView::new(&entries, Some("b"), TreeFilter::Default, "");
    let lines = view.lines(60, &theme(), 5);
    let text: Vec<String> = lines.iter().map(flat).collect();
    let first = text.first().ok_or("no lines")?;
    assert!(
        first.starts_with("╭─ Session Tree ") && first.ends_with('╮'),
        "titled top border: {first}"
    );
    assert!(
        text.iter().any(|line| line.contains("Enter: rewind.")),
        "help row: {text:?}"
    );
    assert!(
        text.iter().any(|line| line.contains("Search:")),
        "search row: {text:?}"
    );
    assert!(
        text.iter()
            .any(|line| line.starts_with('├') && line.ends_with('┤')),
        "section divider: {text:?}"
    );
    assert!(
        text.iter().any(|line| line.contains("› ● user: follow-up")),
        "cursor, active-path bullet and role prefix: {text:?}"
    );
    assert!(
        text.iter().any(|line| line.contains("● assistant: ")),
        "assistant rows carry their role: {text:?}"
    );
    assert_eq!(
        text.last()
            .map(|line| line.starts_with('╰') && line.ends_with('╯')),
        Some(true),
        "closed panel: {text:?}"
    );
    for line in &text {
        assert_eq!(
            line.chars().count(),
            60,
            "every panel row spans the width: {line}"
        );
    }
    Ok(())
}

#[test]
fn tree_scrolls_around_the_selection_with_a_scrollbar() -> TestResult {
    let mut entries = vec![entry("e0", None, 1, "prompt 0")];
    for index in 1..12 {
        entries.push(entry(
            &format!("e{index}"),
            Some(&format!("e{}", index - 1)),
            index + 1,
            &format!("prompt {index}"),
        ));
    }
    let view = TreeView::new(&entries, Some("e11"), TreeFilter::Default, "");
    let lines = view.lines(60, &theme(), 4);
    let text: Vec<String> = lines.iter().map(flat).collect();
    let rows: Vec<&String> = text
        .iter()
        .filter(|line| line.contains("prompt "))
        .collect();
    assert_eq!(rows.len(), 4, "the window holds max_rows rows: {text:?}");
    assert!(
        rows.iter().any(|line| line.contains("prompt 11")),
        "the selection stays visible: {rows:?}"
    );
    assert!(
        rows.iter().any(|line| line.contains('█')),
        "an overflowing list gets a scrollbar thumb: {rows:?}"
    );
    Ok(())
}

#[test]
fn a_query_that_hides_the_selection_moves_it_to_a_visible_row() -> TestResult {
    let entries = vec![
        entry("u1", None, 1, "alpha ask"),
        assistant_entry("a1", Some("u1"), 2, "alpha answer"),
        entry("u2", Some("a1"), 3, "beta ask"),
    ];
    let mut view = TreeView::new(&entries, Some("u2"), TreeFilter::Default, "");
    for c in "alpha".chars() {
        view.handle_key(&yi_tui::keymap::SingleKey {
            code: yi_tui::keymap::KeyCodeValue::Char(c),
            ctrl: false,
            alt: false,
            shift: false,
        });
    }
    let enter = yi_tui::keymap::SingleKey::parse("enter")?;
    match view.handle_key(&enter) {
        TreeResult::Rewind(id) => assert_ne!(id, "u2", "enter acted on a row the query had hidden"),
        _ => return Err("enter must rewind".into()),
    }
    Ok(())
}

#[test]
fn alt_arrows_step_whole_turns() -> TestResult {
    let entries = vec![
        entry("u1", None, 1, "first ask"),
        assistant_entry("a1", Some("u1"), 2, "first answer"),
        entry("u2", Some("a1"), 3, "second ask"),
        assistant_entry("a2", Some("u2"), 4, "second answer"),
    ];
    let mut view = TreeView::new(&entries, Some("a2"), TreeFilter::Default, "");
    let up = yi_tui::keymap::SingleKey::parse("alt-up")?;
    view.handle_key(&up);
    let enter = yi_tui::keymap::SingleKey::parse("enter")?;
    match view.handle_key(&enter) {
        TreeResult::Rewind(id) => assert_eq!(id, "u2", "alt-up lands on the turn's user message"),
        _ => return Err("enter must rewind".into()),
    }
    Ok(())
}

fn assistant_entry(id: &str, parent: Option<&str>, seq: u64, text: &str) -> yi_types::entry::Entry {
    yi_types::entry::Entry::Message {
        id: id.to_owned(),
        message: yi_types::message::AgentMessage::Assistant {
            content: vec![yi_types::message::Content::Text {
                text: text.to_owned(),
                text_signature: None,
            }],
            api: "faux".to_owned(),
            provider: "faux".to_owned(),
            model: "faux-1".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: yi_types::message::Usage::zero(),
            stop_reason: yi_types::message::StopReason::Stop,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 0,
        },
        terminate: None,
        parent_id: parent.map(str::to_owned),
        seq,
        timestamp: 0,
    }
}

#[test]
fn loose_list_keeps_each_marker_on_its_item_line() -> TestResult {
    let theme = theme();
    let source = "1. **read** — Read a file.\n\n2. **edit** — Patch a file.\n";
    let text: Vec<String> = yi_tui::markdown::render(source, 60, &theme)
        .iter()
        .map(flat)
        .collect();
    assert!(
        text.iter()
            .any(|l| l.starts_with("1. ") && l.contains("read")),
        "the ordered marker leads its own text: {text:?}"
    );
    assert!(
        text.iter()
            .any(|l| l.starts_with("2. ") && l.contains("edit")),
        "every item keeps its marker: {text:?}"
    );
    assert!(
        !text.iter().any(|l| l.trim() == "1." || l.trim() == "2."),
        "no marker is stranded on a line of its own: {text:?}"
    );
    Ok(())
}

#[test]
fn loose_bullets_keep_their_glyph_and_tight_ones_stay_dense() -> TestResult {
    let theme = theme();
    let loose: Vec<String> = yi_tui::markdown::render("- alpha\n\n- beta\n", 60, &theme)
        .iter()
        .map(flat)
        .collect();
    assert_eq!(
        loose,
        vec!["‣ alpha".to_owned(), String::new(), "‣ beta".to_owned()],
        "a loose list keeps its author's breathing room"
    );
    let tight: Vec<String> = yi_tui::markdown::render("- alpha\n- beta\n", 60, &theme)
        .iter()
        .map(flat)
        .collect();
    assert_eq!(
        tight,
        vec!["‣ alpha".to_owned(), "‣ beta".to_owned()],
        "a tight list stays dense"
    );
    Ok(())
}

#[test]
fn wrapped_items_hang_under_their_marker_text() -> TestResult {
    let theme = theme();
    let source = "10. a much longer item that must wrap across the line\n";
    let text: Vec<String> = yi_tui::markdown::render(source, 40, &theme)
        .iter()
        .map(flat)
        .collect();
    let continuation = text
        .get(1)
        .ok_or("a 40-column render of this item wraps to two lines")?;
    assert!(
        continuation.starts_with("    ") && !continuation.starts_with("     "),
        "continuation clears the four-column `10. ` marker: {text:?}"
    );
    Ok(())
}

#[test]
fn nested_items_hang_under_their_own_marker() -> TestResult {
    let theme = theme();
    let source = "- outer\n  - nested bullet with enough text that it wraps onto another line\n";
    let text: Vec<String> = yi_tui::markdown::render(source, 40, &theme)
        .iter()
        .map(flat)
        .collect();
    let nested = text
        .iter()
        .position(|l| l.contains("nested bullet"))
        .ok_or("the nested item renders")?;
    let continuation = text
        .get(nested + 1)
        .ok_or("the nested item wraps at 40 columns")?;
    assert!(
        continuation.starts_with("    ") && !continuation.starts_with("     "),
        "a nested continuation clears both markers: {text:?}"
    );
    Ok(())
}

#[test]
fn a_finished_write_states_its_outcome_without_switching_modes() -> TestResult {
    let cell = tool_cell(
        "write",
        "",
        "Wrote 36 bytes to /tmp/x",
        &serde_json::Value::Null,
        false,
    );
    let lines = rendered(&cell, 80, TranscriptMode::Normal);
    assert!(
        lines.iter().any(|line| line.contains("Wrote 36 bytes")),
        "{lines:?}"
    );
    Ok(())
}

#[test]
fn a_failed_call_shows_why_in_every_mode() -> TestResult {
    let cell = tool_cell(
        "bash",
        "",
        "error[E0308]: mismatched types\n  --> a.rs:1",
        &serde_json::Value::Null,
        true,
    );
    for mode in [
        TranscriptMode::Normal,
        TranscriptMode::Thinking,
        TranscriptMode::Verbose,
    ] {
        let lines = rendered(&cell, 80, mode);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("error[E0308]: mismatched types")),
            "a failure must be legible in {mode:?}: {lines:?}"
        );
    }
    Ok(())
}

/// Feed `thought` and then `prose` through the streaming path the way a
/// reasoning model delivers them, and hand back the app that rendered them.
/// `finish` false stops before `MessageEnd`, which is where a turn commits
/// whatever it was still holding — the one place mid-stream loss is visible.
fn streamed_thought(thought: &str, prose: &str, finish: bool) -> yi_tui::app::App {
    streamed_thought_in(TranscriptMode::Thinking, thought, prose, finish)
}

/// The same stream under `mode`, reached by cycling from the default the way a
/// reader does, so the mode-specific commit paths are the ones exercised.
fn streamed_thought_in(
    mode: TranscriptMode,
    thought: &str,
    prose: &str,
    finish: bool,
) -> yi_tui::app::App {
    let mut app = test_app();
    while app.mode() != mode {
        app.cycle_mode();
    }
    let message = |thinking: &str, text: &str| {
        let mut content = vec![yi_runtime::faux::faux_thinking(thinking)];
        if !text.is_empty() {
            content.push(yi_runtime::faux::faux_text(text));
        }
        yi_runtime::faux::faux_assistant_message(content, yi_types::message::StopReason::Stop)
    };
    let update =
        |partial: yi_types::message::AgentMessage| yi_types::event::AgentEvent::MessageUpdate {
            // A delta is a delta (D145): a test hands the reducer a whole message as `Done`.
            assistant_message_event: yi_types::event::AssistantMessageEvent::Done {
                reason: yi_types::message::StopReason::Stop,
                message: partial,
            },
        };
    app.reduce_agent(yi_types::event::AgentEvent::AgentStart);
    let mut cut = 8;
    while cut < thought.len() {
        while !thought.is_char_boundary(cut.min(thought.len())) {
            cut += 1;
        }
        let partial = message(thought.get(..cut.min(thought.len())).unwrap_or(thought), "");
        app.reduce_agent(update(partial));
        cut += 17;
    }
    app.reduce_agent(update(message(thought, prose)));
    if finish {
        app.reduce_agent(yi_types::event::AgentEvent::MessageEnd {
            message: message(thought, prose),
        });
    }
    app
}

#[test]
fn a_long_thought_reaches_scrollback_and_outlives_the_prose_that_follows() -> TestResult {
    // Three paragraphs so the head is well past the live region's tail, which
    // keeps only half a screen and drops everything above it.
    let thought = "First step of it.\n\nSecond step of it.\n\nThird step of it.\n";
    // Two paragraphs of prose so the answer's own stable prefix commits
    // mid-stream: a thought that waits for the end of the turn lands under it.
    let mut app = streamed_thought_in(
        TranscriptMode::Verbose,
        thought,
        "The answer.\n\nAnd the rest of it.\n",
        true,
    );
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    for step in ["First step", "Second step", "Third step"] {
        assert!(
            committed.iter().any(|line| line.contains(step)),
            "every paragraph of the thought commits, not just the tail: {committed:?}"
        );
    }
    assert_eq!(
        committed
            .iter()
            .filter(|line| line.contains("First step"))
            .count(),
        1,
        "the thought commits once, not once per paragraph: {committed:?}"
    );
    let label = committed
        .iter()
        .position(|line| line.contains("First step"))
        .ok_or("no thought row")?;
    let answer = committed
        .iter()
        .position(|line| line.contains("The answer."))
        .ok_or("no prose")?;
    assert!(
        label < answer,
        "reasoning lands above the prose it preceded: {committed:?}"
    );
    Ok(())
}

/// The default shape a model produces: one short paragraph with no newline, so
/// no stable cut ever fires for it. Two prose paragraphs make the answer's own
/// first paragraph commit mid-stream — a thought that waits for `MessageEnd`
/// lands under the answer it preceded.
#[test]
fn a_short_unterminated_thought_still_lands_above_the_answer() -> TestResult {
    let mut app = streamed_thought("I should just say ok.", "ok.\n\nThat is all.\n", true);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let label = committed
        .iter()
        .position(|line| thought_note(line).is_some_and(|note| note.ends_with(" · 21 chars")))
        .ok_or_else(|| format!("no thought row: {committed:?}"))?;
    let answer = committed
        .iter()
        .position(|line| line.contains("ok.") && !line.contains("say ok."))
        .ok_or("no prose")?;
    assert!(
        label < answer,
        "a one-line thought lands above the prose it preceded: {committed:?}"
    );
    assert_eq!(
        committed
            .iter()
            .filter(|line| thought_note(line).is_some())
            .count(),
        1,
        "the thought commits once: {committed:?}"
    );
    Ok(())
}

/// `normal` never commits a thought on its own cuts, so the whole of it used to
/// wait for `MessageEnd` — and its count row followed the answer.
#[test]
fn a_short_unterminated_thought_still_lands_above_the_answer_in_normal_mode() -> TestResult {
    let mut app = streamed_thought_in(
        TranscriptMode::Normal,
        "I should just say ok.",
        "ok.\n\nThat is all.\n",
        true,
    );
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let label = committed
        .iter()
        .position(|line| thought_note(line).is_some_and(|note| note.ends_with(" · 21 chars")))
        .ok_or_else(|| format!("no one-line count row: {committed:?}"))?;
    let answer = committed
        .iter()
        .position(|line| line.contains("ok."))
        .ok_or("no prose")?;
    assert!(
        label < answer,
        "the count row lands above the prose it preceded: {committed:?}"
    );
    Ok(())
}

/// Dies with the thought's row above the step lines: a folded thought belongs to the call it led
/// to, and that call's result closes one step and opens the next before its card.
#[test]
fn a_thought_before_a_step_lands_under_the_steps_own_line() -> TestResult {
    use yi_types::event::AgentEvent;
    let mut app = test_app();
    let bash = |app: &mut yi_tui::app::App, id: &str, command: &str, text: &str| {
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: id.to_owned(),
            tool_name: "bash".to_owned(),
            args: serde_json::json!({ "command": command }),
        });
        common::tool_ended(app, (id, "bash"), text, false, serde_json::Value::Null);
    };
    app.reduce_agent(AgentEvent::AgentStart);
    bash(
        &mut app,
        "c1",
        "echo hi > note.txt",
        "wrote it\n[todo: now running: t1 \"Write the note\" (1 of 3)]",
    );
    let message = yi_runtime::faux::faux_assistant_message(
        vec![yi_runtime::faux::faux_thinking("Now commit the note.")],
        yi_types::message::StopReason::ToolUse,
    );
    app.reduce_agent(AgentEvent::MessageEnd { message });
    bash(
        &mut app,
        "c2",
        "git commit -am note",
        "committed\n[todo: t1 done · now running: t2 \"Commit the note\" (2 of 3) · proof: wrote note.txt]",
    );
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let at = |what: &str, found: &dyn Fn(&str) -> bool| {
        (committed.iter().position(|line| found(line)))
            .ok_or_else(|| format!("no {what}: {committed:#?}"))
    };
    let close = at("close line", &|line| {
        line.starts_with('─') && line.contains("✓ 1 Write the note · wrote note.txt")
    })?;
    let open = at("open line", &|line| {
        line.starts_with("━━ ▶ 2 of 3  Commit the note ━")
    })?;
    let thought = at("thought note", &|line| {
        thought_note(line).is_some_and(|note| note.ends_with("20 chars"))
    })?;
    let head = at("second card", &|line| {
        line.starts_with("$ git commit -am note")
    })?;
    assert!(
        close < open && open < thought && thought + 1 == head,
        "close {close}, open {open}, thought {thought}, head {head}: {committed:#?}"
    );
    assert!(
        !committed.iter().any(|line| line.contains("[todo:")),
        "the tick row is drawn as lines, never in a card: {committed:#?}"
    );
    Ok(())
}

/// The note a folded thought leaves, on its own row, a call's first row or the answer's rule:
/// `$ ls   ∴ 24s · 338 chars  2 lines` reads `24s · 338 chars`.
fn thought_note(line: &str) -> Option<&str> {
    let (_, note) = line.split_once("∴ ")?;
    let note = note.split("  ").next()?;
    Some(note.trim_end().trim_end_matches('─').trim_end())
}

/// M3 (D107): every `Cell` family that commits to scrollback names the pair
/// test where its dependent finishes first, or says it has none. The match is
/// exhaustive, so a new variant fails to compile until it does.
fn antecedent(cell: &Cell) -> Option<&'static str> {
    match cell {
        Cell::Assistant { .. } => Some("a_short_unterminated_thought_still_lands_above_the_answer"),
        Cell::User { .. }
        | Cell::Thought { .. }
        | Cell::Tool(_)
        | Cell::Explored(_)
        | Cell::Advisory { .. }
        | Cell::Notice { .. }
        | Cell::Hosts { .. }
        | Cell::SecretOutcome { .. }
        | Cell::Footer { .. }
        | Cell::Rule { .. }
        | Cell::Divider => None,
        Cell::Section(_) => Some("a_thought_before_a_step_lands_under_the_steps_own_line"),
    }
}

#[test]
fn every_cell_family_names_its_antecedent() -> TestResult {
    let prose = Cell::Assistant {
        markdown: String::new(),
    };
    assert!(
        antecedent(&prose).is_some_and(|name| name.contains("thought")),
        "prose depends on the thought before it"
    );
    assert_eq!(antecedent(&Cell::Divider), None);
    Ok(())
}

#[test]
fn one_unbroken_paragraph_still_reaches_scrollback() -> TestResult {
    // No blank line anywhere, so `stable_cut` never fires and every row past
    // the live tail used to be dropped with nothing scrollable behind it.
    let thought = "one two three four five six seven eight nine ten ".repeat(40);
    let prose = "alpha bravo charlie delta echo foxtrot golf hotel india ".repeat(40);
    let mut app = streamed_thought(&thought, &prose, false);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let rows = committed.len();
    assert!(
        rows > yi_tui::render::live_tail_rows(24),
        "more than the live region can hold reached scrollback: {rows} rows"
    );
    for line in &committed {
        assert!(
            !line.contains("onetwo") && !line.contains("alphabravo"),
            "a forced cut lands on a word boundary: {line:?}"
        );
    }
    // A short body row is a seam showing through, unless it is the thought's own
    // last row: the forced cut snaps to the last word of the row it lands on.
    let short: Vec<&String> = committed
        .windows(2)
        .filter(|pair| {
            pair.iter()
                .all(|l| l.trim_start().starts_with(char::is_alphabetic))
        })
        .filter_map(|pair| pair.first())
        .filter(|line| line.chars().count() < 60)
        .collect();
    assert!(short.is_empty(), "the seams wrap flush: {short:?}");
    // The forced cut suppresses the blank line between its own slices, but the
    // one that opens the answer is a block break and keeps its air.
    let opens = committed
        .iter()
        .position(|line| line.starts_with('\u{2022}'))
        .ok_or("no prose block")?;
    assert_eq!(
        committed.get(opens.wrapping_sub(1)).map(String::as_str),
        Some(""),
        "the answer opens under a blank line: {:?}",
        committed.get(opens.saturating_sub(2)..=opens)
    );
    Ok(())
}

/// Dies when the fold counts one slice: `verbose` commits a thought paragraph by paragraph, and
/// `normal` folds the merged cell to one count of the whole thought, not of its last paragraph.
#[test]
fn a_thought_sliced_in_verbose_folds_to_one_count_of_all_its_chars() -> TestResult {
    let mut app = streamed_thought_in(
        TranscriptMode::Verbose,
        "One.\n\nTwo.\n\nThree.\n",
        "The answer.\n",
        true,
    );
    app.cycle_mode();
    assert_eq!(app.mode(), TranscriptMode::Normal);
    let lines: Vec<String> = app.reflowed(200).iter().map(flat).collect();
    assert!(
        lines
            .iter()
            .any(|line| { thought_note(line).is_some_and(|note| note.ends_with(" · 19 chars")) }),
        "the count covers the whole thought, not its last slice: {lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("Two.")),
        "normal keeps the body folded away: {lines:?}"
    );
    Ok(())
}

#[test]
fn cycling_the_transcript_mode_rewrites_what_is_already_on_screen() -> TestResult {
    let mut app = streamed("A paragraph.\n");
    let result = yi_types::event::ToolResult {
        content: vec![yi_types::message::Content::Text {
            text: "[a.rs#CF8C]\n1:one\n2:two".to_owned(),
            text_signature: None,
        }],
        details: serde_json::Value::Null,
        usage: None,
        added_tool_names: None,
        terminate: None,
    };
    app.reduce_agent(yi_types::event::AgentEvent::ToolExecutionEnd {
        tool_call_id: "t1".to_owned(),
        tool_name: "read".to_owned(),
        result,
        is_error: false,
    });
    // A read-only call is held until its run closes, so the turn has to end
    // before the cell is in the committed history this test reads.
    app.reduce_agent(yi_types::event::AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let shown = app.reflowed(200).iter().map(flat).collect::<Vec<_>>();
    assert!(
        shown.iter().any(|line| line.contains("2 lines")),
        "{shown:?}"
    );
    // The default view carries the first rows of a result; `normal` is the fold.
    assert!(
        shown.iter().any(|line| line.contains("   1 one")),
        "{shown:?}"
    );
    app.cycle_mode();
    app.cycle_mode();
    assert_eq!(app.mode(), TranscriptMode::Normal);
    let normal = app.reflowed(200).iter().map(flat).collect::<Vec<_>>();
    assert!(
        !normal.iter().any(|line| line.contains("one")),
        "normal keeps the body folded away: {normal:?}"
    );
    app.cycle_mode();

    // Ctrl+O must both change the mode and ask for the rows above the viewport
    // to be rebuilt; without the repaint request the cells already committed
    // keep the body they were drawn with and the toggle looks inert.
    let key = KeyInput::Single(SingleKey {
        code: KeyCodeValue::Char('o'),
        ctrl: true,
        alt: false,
        shift: false,
    });
    assert_eq!(
        default_keymap().resolve(&key, &EvalContext::default()),
        Some(Action::ToggleExpand),
        "ctrl-o must still be the mode toggle"
    );
    assert_eq!(
        app.mode(),
        TranscriptMode::Thinking,
        "reasoning is on by default; normal is what a reader opts into"
    );
    app.cycle_mode();
    assert_eq!(app.mode(), TranscriptMode::Verbose);
    assert!(
        app.take_pending_repaint(),
        "the toggle must request a repaint"
    );

    let verbose = app.reflowed(200).iter().map(flat).collect::<Vec<_>>();
    assert!(
        verbose.iter().any(|line| line.contains("   1 one")),
        "{verbose:?}"
    );
    assert!(
        !verbose.iter().any(|line| line.contains("CF8C")),
        "{verbose:?}"
    );
    Ok(())
}

#[test]
fn the_reflow_debounce_rebuilds_once_at_the_settled_width() -> TestResult {
    use std::time::Instant;
    use yi_tui::reflow::{REFLOW_DEBOUNCE, ReflowState};

    let mut state = ReflowState::default();
    let now = Instant::now();

    // The first width observed has no old-width transcript to repair.
    let first = state.note_width(100);
    assert!(first.initialized && !first.changed);
    assert!(!state.pending_is_due(now));

    // A drag: three widths in quick succession, each pushing the deadline out,
    // so the rebuild runs once at the width the drag settled on.
    for width in [90u16, 80, 72] {
        assert!(state.note_width(width).changed);
        state.schedule_debounced(Some(width), now);
    }
    assert!(!state.pending_is_due(now + REFLOW_DEBOUNCE / 2));
    assert!(state.pending_is_due(now + REFLOW_DEBOUNCE));

    // While the rebuild is pending, that width does not need scheduling again.
    assert!(!state.reflow_needed_for_width(72));
    // Once the pending work is taken but not yet done, it does.
    state.clear_pending_reflow();
    assert!(state.reflow_needed_for_width(72));
    // Only the width that actually rebuilt counts as repaired.
    state.mark_reflowed_width(72);
    assert!(!state.reflow_needed_for_width(72));
    // A terminal that settles on its real size after the rebuild still gets one.
    assert!(state.reflow_needed_for_width(74));
    Ok(())
}

#[test]
fn the_row_cap_is_enforced_while_rendering_from_source() -> TestResult {
    use yi_tui::cell::TranscriptMode;
    use yi_tui::history::History;

    let mut history = History::default();
    for n in 1..=200 {
        history.retain(Cell::Notice {
            text: format!("notice {n}"),
        });
    }
    let theme = theme();
    let capped = History::replay(&history, 80, &theme, TranscriptMode::Normal, 20);
    assert!(
        capped.len() <= 21,
        "the cap bounds what is rendered, not what is written afterwards: {}",
        capped.len()
    );
    let text: Vec<String> = capped.iter().map(flat).collect();
    assert!(
        text.iter().any(|line| line.contains("notice 200")),
        "the newest rows are the ones kept: {text:?}"
    );
    assert!(
        !text.iter().any(|line| line.contains("notice 1 ")),
        "the oldest rows fall outside the cap: {text:?}"
    );
    Ok(())
}

/// A replay chunk that lands after a paint renders newest-first up to the cap, never every
/// cell in it, and a later append still extends the same window.
#[test]
fn an_append_after_a_paint_renders_only_the_tail() -> TestResult {
    use yi_tui::cell::TranscriptMode;
    use yi_tui::history::History;

    let theme = theme();
    let mut history = History::default();
    let _ = History::replay(&history, 80, &theme, TranscriptMode::Normal, 20);
    for n in 1..=200 {
        history.retain(Cell::Notice {
            text: format!("notice {n}"),
        });
    }
    let shown: Vec<String> = History::replay(&history, 80, &theme, TranscriptMode::Normal, 20)
        .iter()
        .map(flat)
        .collect();
    assert!(
        shown.iter().any(|line| line.contains("notice 200")),
        "{shown:?}"
    );
    assert!(
        !shown.iter().any(|line| line.contains("notice 1 ")),
        "{shown:?}"
    );
    history.retain(Cell::Notice {
        text: "notice 201".to_owned(),
    });
    let shown: Vec<String> = History::replay(&history, 80, &theme, TranscriptMode::Normal, 20)
        .iter()
        .map(flat)
        .collect();
    assert!(
        shown.iter().any(|line| line.contains("notice 201")),
        "{shown:?}"
    );
    Ok(())
}

/// The blanket per-iteration request made every turn draw at the 16 ms frame
/// ceiling — five frames per visible spinner step, four of them byte-identical.
/// Waking on the spinner's own boundary is what lets the request be dropped
/// without the glyph stepping unevenly: a fixed interval beats against the
/// 80 ms period and the step lands late by a drifting amount.
#[test]
fn the_turn_timer_wakes_on_the_spinner_boundary_not_a_fixed_interval() -> TestResult {
    use std::time::Duration;
    use yi_tui::app::next_spinner_wake;

    // Just past a step: nearly a whole period left.
    assert_eq!(next_spinner_wake(81), Duration::from_millis(79));
    // Just before the next: a sliver.
    assert_eq!(next_spinner_wake(159), Duration::from_millis(1));
    // Exactly on a boundary: a full period, never zero — a zero wake would spin
    // the loop instead of sleeping.
    assert_eq!(next_spinner_wake(160), Duration::from_millis(80));
    assert_eq!(next_spinner_wake(0), Duration::from_millis(80));

    // Every wake lands inside one period and none is zero, at any offset.
    for elapsed in 0u128..500 {
        let wake = next_spinner_wake(elapsed);
        assert!(
            wake > Duration::ZERO && wake <= Duration::from_millis(80),
            "elapsed {elapsed} produced {wake:?}"
        );
        // The wake must land exactly on a step boundary, or the glyph drifts.
        let landed = elapsed + wake.as_millis();
        assert_eq!(landed % 80, 0, "elapsed {elapsed} wakes off-boundary");
    }
    Ok(())
}

/// A still is replayed by a real emulator, which advances two columns after a wide symbol; text
/// after it must land where the buffer has it, or every still shifts right past a CJK glyph.
#[test]
fn a_frame_dump_keeps_text_after_a_wide_symbol_in_its_column() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 1));
    buffer.set_string(0, 0, "│make the rail calmer 易 x", Style::default());
    let ansi = yi_tui::capture::buffer_to_ansi(&buffer)?;
    // A spare row: the unfixed dump writes one cell past the edge and wraps onto it.
    let mut parser = vt100::Parser::new(2, 30, 0);
    parser.process(&ansi);
    let column = |symbol: &str| {
        (0..30).find(|&col| {
            parser
                .screen()
                .cell(0, col)
                .is_some_and(|cell| cell.contents() == symbol)
        })
    };
    assert_eq!(column("易"), Some(22));
    assert_eq!(column("x"), Some(25), "{:?}", parser.screen().contents());
    Ok(())
}

/// The still image a reviewer sees is rendered from this dump, so it has to
/// carry the styling — a frame that serializes to bare text proves nothing
/// about how the UI looks.
#[test]
fn a_frame_dump_carries_style_not_just_text() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Color;

    let mut buffer = Buffer::empty(Rect::new(0, 0, 6, 2));
    buffer.set_string(
        0,
        0,
        "yi",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );
    buffer.set_string(0, 1, "ok", Style::default().fg(Color::Red));
    let ansi = String::from_utf8(yi_tui::capture::buffer_to_ansi(&buffer)?)?;

    assert!(
        ansi.starts_with("\x1b[0m\x1b[H"),
        "the dump must open from a clean style at the origin: {ansi:?}"
    );
    // Rows are placed, never newline-terminated: 24 newlines on a 24-row
    // screen scroll the frame off itself and the still renders blank.
    assert!(
        !ansi.contains('\n'),
        "a placed frame carries no newlines: {ansi:?}"
    );
    assert!(
        ansi.contains("\x1b[2;1H"),
        "the second row is placed, not flowed: {ansi:?}"
    );
    assert!(ansi.contains("yi") && ansi.contains("ok"), "{ansi:?}");
    assert!(
        ansi.contains("\x1b[1m"),
        "bold must survive the dump: {ansi:?}"
    );
    // Crossterm writes the ANSI palette in indexed form: cyan is 6, red 1.
    assert!(
        ansi.contains("\x1b[38;5;6") && ansi.contains("\x1b[38;5;1"),
        "both foreground colours must reach the dump: {ansi:?}"
    );
    Ok(())
}

fn cast_payloads(path: &std::path::Path) -> Result<Vec<String>, Box<dyn Error>> {
    let text = std::fs::read_to_string(path)?;
    let mut payloads = Vec::new();
    for line in text.lines().skip(1) {
        let event: serde_json::Value = serde_json::from_str(line)?;
        payloads.push(event[2].as_str().unwrap_or_default().to_owned());
    }
    Ok(payloads)
}

/// asciicast payloads are JSON strings, and crossterm hands the writer
/// arbitrary byte chunks — a box-drawing character split across two of them
/// must reassemble rather than corrupt the line or vanish.
#[test]
fn a_character_split_across_writes_survives_the_cast() -> TestResult {
    use std::io::Write;

    let dir = Scratch::new("yi-cast-utf8")?;
    let path = dir.join("run.cast");
    let mut cast = yi_tui::capture::CastWriter::create(&path, 80, 24)?;
    // "─" is e2 94 80: two bytes now, the third only after a flush.
    cast.write_all(b"a\xe2\x94")?;
    cast.flush()?;
    let first = cast_payloads(&path)?;
    assert_eq!(
        first,
        vec!["a".to_owned()],
        "the partial character must wait"
    );

    cast.write_all(b"\x80b")?;
    cast.flush()?;
    let second = cast_payloads(&path)?;
    assert_eq!(
        second.concat(),
        "a─b",
        "the completed character belongs to the next event: {second:?}"
    );

    // A byte that can never complete is dropped, not held forever.
    cast.write_all(b"\xffok")?;
    cast.flush()?;
    let third = cast_payloads(&path)?;
    assert_eq!(
        third.concat(),
        "a─bok",
        "invalid bytes stall nothing: {third:?}"
    );
    Ok(())
}

/// The drive loop redraws every couple of milliseconds. Every call that
/// carries no change — an empty diff, a cursor already hidden, the
/// synchronized-update bracket — must leave the recording untouched, or a
/// minute of idling buries the frames a reviewer came for.
#[test]
fn an_unchanged_frame_records_nothing() -> TestResult {
    use ratatui::backend::Backend;
    use std::io::Write;

    let dir = Scratch::new("yi-cast-idle")?;
    let path = dir.join("run.cast");
    let mut backend = yi_tui::capture::RecordingBackend::new(
        80,
        24,
        Some(&path),
        yi_tui::colors::ColorTier::Ansi16,
    )?;
    // Exactly what `render::draw` does on a tick that changed nothing.
    let idle_tick = |backend: &mut yi_tui::capture::RecordingBackend| -> TestResult {
        backend.write_all(b"\x1b[?2026h")?;
        Write::flush(backend)?;
        backend.draw(std::iter::empty())?;
        backend.hide_cursor()?;
        Backend::flush(backend)?;
        backend.write_all(b"\x1b[?2026l")?;
        Write::flush(backend)?;
        Ok(())
    };
    // The first tick hides the cursor for real, so it earns one event.
    idle_tick(&mut backend)?;
    let first = cast_payloads(&path)?;
    assert_eq!(first, vec!["\x1b[?25l".to_owned()], "{first:?}");

    for _ in 0..200 {
        idle_tick(&mut backend)?;
    }
    let idle = cast_payloads(&path)?;
    assert_eq!(idle, first, "200 more idle ticks wrote {:?}", &idle[1..]);

    // One real change still lands, so the filter is not simply off.
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_symbol("x");
    backend.draw(std::iter::once((0, 0, &cell)))?;
    Backend::flush(&mut backend)?;
    let changed = cast_payloads(&path)?;
    assert_eq!(
        changed.len(),
        first.len() + 1,
        "one changed frame, one event: {changed:?}"
    );
    assert!(
        changed.last().is_some_and(|last| last.contains('x')),
        "{changed:?}"
    );
    Ok(())
}

/// `RecordingBackend` replaced `HeadlessBackend`, and a second drive loop
/// (yi-console) constructs its screen through ratatui's own `Terminal`
/// rather than Yi's. Recording off, it must still be a drop-in there.
#[test]
fn the_recording_backend_drops_into_a_plain_ratatui_terminal() -> TestResult {
    let backend =
        yi_tui::capture::RecordingBackend::new(80, 24, None, yi_tui::colors::ColorTier::Ansi16)?;
    let mut terminal = ratatui::Terminal::new(backend)?;
    terminal.draw(|frame| {
        frame.render_widget(ratatui::widgets::Paragraph::new("console"), frame.area());
    })?;
    assert!(
        terminal.backend().screen().contains("console"),
        "the screen accessor replaces the old tuple field: {}",
        terminal.backend().screen()
    );
    Ok(())
}

/// Incident: `/plantree` shadowed `/plan` the moment it entered the table —
/// the popup preserved table order, so typing a whole command's name and
/// pressing Enter ran the longer one that merely started with it.
#[test]
fn typing_a_commands_whole_name_selects_it_over_a_longer_one()
-> Result<(), Box<dyn std::error::Error>> {
    use yi_tui::popup::ListPopup;
    let mut popup = ListPopup::new(
        '/',
        vec![
            "plantree".to_owned(),
            "plan".to_owned(),
            "planner".to_owned(),
        ],
    );
    popup.query = "plan".to_owned();
    let first = popup
        .filtered()
        .first()
        .map(|item| (*item).clone())
        .ok_or("the query matches three commands")?;
    assert_eq!(first, "plan");
    popup.query = "plant".to_owned();
    let narrowed: Vec<String> = popup.filtered().into_iter().cloned().collect();
    assert_eq!(narrowed, vec!["plantree".to_owned()]);
    Ok(())
}

/// Incident: a child error landing on a non-ASCII byte 80 panicked the render
/// thread — `String::truncate` cuts at a byte index, not a char boundary.
#[test]
fn a_multibyte_error_never_panics_the_task_cell() -> TestResult {
    use unicode_width::UnicodeWidthStr;
    use yi_tui::cell::{TaskCell, TaskStatus};
    let cell = TaskCell {
        child_id: "c1".to_owned(),
        description: "trace".to_owned(),
        status: TaskStatus::Failed,
        last_tool: None,
        toolcalls: 0,
        tokens: 0,
        elapsed_ms: 0,
        // Two bytes, then three-byte characters: no cut by a byte count lands on a boundary.
        error: Some(format!("é{}", "€".repeat(100))),
        spawn: None,
        answer: None,
        activity: yi_types::subagent::ChildActivity::Waiting,
        flag: None,
        outcome: None,
        cost: None,
    };
    let child = yi_tui::roster::Child {
        cell: &cell,
        elapsed_ms: cell.elapsed_ms,
        leaves_in: None,
        held: false,
    };
    let drawn = yi_tui::roster::lines(std::slice::from_ref(&child), 120, &theme());
    let rows: Vec<String> = drawn.iter().map(flat).collect();
    let row = rows
        .iter()
        .find(|row| row.contains("Trace"))
        .ok_or_else(|| format!("no row for the child: {rows:?}"))?;
    assert!(row.contains("Failed") && row.contains("é€"), "{row:?}");
    let kept = row.chars().filter(|c| *c == '€').count();
    assert!(
        (1..100).contains(&kept),
        "the error is cut to its cell: {row:?}"
    );
    assert!(row.contains("€…"), "and the cut is named: {row:?}");
    assert!(UnicodeWidthStr::width(row.as_str()) <= 120, "{row:?}");
    Ok(())
}

/// Incident: the same class in the popup's list item — a string truncated to
/// a terminal width must never cut mid-character.
#[test]
fn a_multibyte_popup_item_never_panics() -> TestResult {
    use yi_tui::popup::{BottomView, ListPopup};
    let popup = ListPopup::new('/', vec!["€".repeat(200)]);
    for width in 5..60 {
        let _ = popup.lines(width, &theme());
    }
    Ok(())
}

/// A bold paragraph wore the heading's colour, a third-level heading matched the second, and
/// every code span was one orange: weight is emphasis, hue is level, and a path reads as one.
#[test]
fn emphasis_is_weight_and_a_path_in_code_takes_the_read_hue() -> TestResult {
    let theme = theme();
    let lines = yi_tui::markdown::render(
        "# Title\n\n**Yi is bold.** See `crates/x.rs` and `foo()`.\n\n### Third\n\n- one\n",
        60,
        &theme,
    );
    let span = |needle: &str| {
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content.contains(needle))
            .cloned()
            .ok_or_else(|| format!("no span {needle:?}"))
    };
    let bold = span("Yi is bold.")?;
    assert!(bold.style.add_modifier.contains(Modifier::BOLD));
    assert_ne!(
        bold.style.fg,
        Some(theme.accent),
        "bold prose is not heading-coloured"
    );
    let title_at = lines
        .iter()
        .position(|l| flat(l).contains("Title"))
        .ok_or("title")?;
    assert!(
        flat(&lines[title_at + 1]).starts_with('━'),
        "a rule under the top heading: {:?}",
        flat(&lines[title_at + 1])
    );
    assert_eq!(span("Third")?.style.fg, Some(theme.text));
    assert_eq!(span("crates/x.rs")?.style.fg, Some(theme.cyan));
    assert_eq!(span("foo()")?.style.fg, Some(theme.orange));
    assert!(
        lines
            .iter()
            .any(|l| flat(l).trim_start().starts_with("‣ one")),
        "the list marker is not the assistant gutter"
    );
    Ok(())
}

/// Each cell padded its own seam, so blocks met across two or three empty rows.
#[test]
fn blocks_meet_across_one_blank_row_on_replay() -> TestResult {
    use yi_tui::history::History;

    let mut history = History::default();
    history.retain(Cell::Assistant {
        markdown: "A paragraph.\n".to_owned(),
    });
    history.retain(Cell::Thought {
        markdown: "a thought".to_owned(),
        took: None,
    });
    history.retain(Cell::Assistant {
        markdown: "# Heading\n\nMore.\n".to_owned(),
    });
    let rows: Vec<String> = History::replay(&history, 80, &theme(), TranscriptMode::Thinking, 100)
        .iter()
        .map(flat)
        .collect();
    let mut run = 0;
    for row in &rows {
        run = if row.trim().is_empty() { run + 1 } else { 0 };
        assert!(run <= 1, "two blank rows in a row: {rows:?}");
    }
    Ok(())
}

/// Incident: a table taller than the live region was force-cut through its body while it
/// streamed, and every row below the cut reached scrollback as raw pipes.
#[test]
fn a_streaming_table_is_never_cut_through_its_body() -> TestResult {
    let mut source = "Here it is.\n\n| crate | role |\n| --- | --- |\n".to_owned();
    for index in 0..30 {
        source.push_str(&format!("| crate-{index} | role {index} |\n"));
    }
    let mut app = streamed(&source);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    assert!(
        committed.iter().any(|line| line.contains("crate-29")),
        "{committed:?}"
    );
    assert!(
        !committed.iter().any(|line| line.contains("| ")),
        "no row reached scrollback as raw pipes: {committed:?}"
    );
    Ok(())
}

fn read_result(text: &str) -> yi_types::event::ToolResult {
    yi_types::event::ToolResult {
        content: vec![yi_types::message::Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }],
        details: serde_json::Value::Null,
        usage: None,
        added_tool_names: None,
        terminate: None,
    }
}

/// Incident: a run of reads was held back until something else was said, and reasoning
/// committed without saying it, so the calls landed under the thought that followed them.
#[test]
fn a_run_of_reads_commits_above_the_reasoning_that_follows_it() -> TestResult {
    let mut app = streamed("Looking.\n");
    for id in ["t1", "t2"] {
        app.reduce_agent(yi_types::event::AgentEvent::ToolExecutionEnd {
            tool_call_id: id.to_owned(),
            tool_name: "read".to_owned(),
            result: read_result("[a.rs#CF8C]\n1:one"),
            is_error: false,
        });
    }
    let message = yi_runtime::faux::faux_assistant_message(
        vec![yi_runtime::faux::faux_thinking(
            "Pondering the reads.\n\nStill pondering.\n",
        )],
        yi_types::message::StopReason::Stop,
    );
    app.reduce_agent(yi_types::event::AgentEvent::MessageUpdate {
        assistant_message_event: yi_types::event::AssistantMessageEvent::Done {
            reason: yi_types::message::StopReason::Stop,
            message: message.clone(),
        },
    });
    app.reduce_agent(yi_types::event::AgentEvent::MessageEnd { message });
    // A folded thought is held for what it led to; the turn's end lands it.
    app.reduce_agent(yi_types::event::AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let explored = committed
        .iter()
        .position(|line| line.starts_with("→"))
        .ok_or(format!("no run: {committed:?}"))?;
    let thought = (committed
        .iter()
        .position(|line| thought_note(line).is_some()))
    .ok_or(format!("no thought: {committed:?}"))?;
    assert!(explored < thought, "{committed:?}");
    Ok(())
}

/// Incident: every streamed event returned a scrolled pane to the bottom. Held above it,
/// the rows a reader is on stay put while the turn writes below; at zero the view follows.
#[test]
fn a_scrolled_pane_holds_still_while_the_transcript_grows() -> TestResult {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    let mut app = streamed("Start.\n");
    for index in 0..40 {
        app.commit_cell(&Cell::Notice {
            text: format!("note {index}"),
        });
    }
    let area = Rect::new(0, 0, 60, 16);
    let top = |app: &mut yi_tui::app::App, scroll: &mut usize| {
        let mut buffer = Buffer::empty(area);
        let _ = yi_tui::render::paint_pane(app, None, &mut buffer, area, scroll);
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    let mut scroll = 0;
    let _ = top(&mut app, &mut scroll);
    scroll = 6;
    let before = top(&mut app, &mut scroll);
    for index in 40..45 {
        app.commit_cell(&Cell::Notice {
            text: format!("note {index}"),
        });
    }
    let after = top(&mut app, &mut scroll);
    assert_eq!(before.first(), after.first(), "{before:?}\n{after:?}");
    scroll = 0;
    let bottom = top(&mut app, &mut scroll);
    assert!(
        bottom.iter().any(|row| row.contains("note 44")),
        "at zero the view follows the turn: {bottom:?}"
    );
    Ok(())
}

/// A bare path or URL in running prose marks itself; `and/or` is still a word.
#[test]
fn prose_marks_its_paths_and_urls() -> TestResult {
    let theme = theme();
    let lines = yi_tui::markdown::render(
        "Edited crates/tui/src/app.rs:42 and/or Cargo.toml, see https://x.dev/a.",
        80,
        &theme,
    );
    let span = |needle: &str| {
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content.as_ref() == needle)
            .cloned()
            .ok_or_else(|| format!("no span {needle:?} in {lines:?}"))
    };
    assert_eq!(span("crates/tui/src/app.rs:42")?.style.fg, Some(theme.cyan));
    assert_eq!(span("Cargo.toml")?.style.fg, Some(theme.cyan));
    assert_eq!(span("https://x.dev/a")?.style.fg, Some(theme.blue5));
    assert!(
        !lines
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| s.content.as_ref() == "and/or"),
        "a slash alone is not a path"
    );
    Ok(())
}

/// Incident: the space after a call's name kept its subject from ever reading as a path.
#[test]
fn a_call_head_splits_its_path_into_context_and_name() -> TestResult {
    let theme = theme();
    let cell = ToolCell {
        name: "read".to_owned(),
        call_id: "t1".to_owned(),
        status: ToolStatus::Done,
        summary: ToolCell::summary_of("read", "crates/tui/src/app.rs"),
        digest: None,
        preview: Vec::new(),
        elapsed_ms: 0,
        calls: 1,
        details: serde_json::Value::Null,
        pictures: Vec::new(),
    };
    let lines = cell.lines(80, &theme, TranscriptMode::Thinking, 0, "");
    let spans: Vec<&Span<'_>> = lines.iter().flat_map(|l| &l.spans).collect();
    let dir = spans
        .iter()
        .find(|s| s.content.as_ref() == "crates/tui/src/")
        .ok_or(format!("{spans:?}"))?;
    assert_eq!(dir.style, theme.dim_style());
    assert!(spans.iter().any(|s| s.content.as_ref() == "app.rs"));
    Ok(())
}

/// A table whose header has no leading pipe was cut between the header and its rule, so
/// the header committed as a paragraph and the body could never render as a table.
#[test]
fn a_table_without_leading_pipes_keeps_its_header() -> TestResult {
    let mut source = "Here it is.\n\ncrate | role\n| --- | --- |\n".to_owned();
    for index in 0..30 {
        source.push_str(&format!("| crate-{index} | role {index} |\n"));
    }
    let mut app = streamed(&source);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    assert!(
        !committed
            .iter()
            .any(|line| line.contains("| ") || line.contains("crate | role")),
        "{committed:?}"
    );
    Ok(())
}

/// A table early in the unstable tail stopped every later forced cut, so the list items
/// after it never reached scrollback until the list ended.
#[test]
fn text_after_a_streaming_table_still_commits() -> TestResult {
    let mut source = "- crates:\n  | a | b |\n  | --- | --- |\n  | x | y |\n".to_owned();
    for index in 2..60 {
        source.push_str(&format!("- item {index} with a few more words\n"));
    }
    let mut app = streamed_open(&source);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    assert!(
        committed.iter().any(|line| line.contains("item 30")),
        "{committed:?}"
    );
    Ok(())
}

/// A forced cut at a table's first row is a block break, so the table keeps its air.
#[test]
fn a_table_cut_at_its_head_keeps_the_blank_above_it() -> TestResult {
    let mut source = "Here it is.\n\n\n| crate | role |\n| --- | --- |\n".to_owned();
    for index in 0..30 {
        source.push_str(&format!("| crate-{index} | role {index} |\n"));
    }
    let mut app = streamed(&source);
    let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
    let at = committed
        .iter()
        .position(|line| line.contains("Here it is."))
        .ok_or(format!("{committed:?}"))?;
    assert_eq!(
        committed.get(at + 1).map(|line| line.trim()),
        Some(""),
        "{committed:?}"
    );
    Ok(())
}

/// pulldown-cmark splits text at `~`, `[` and `_`, so a path marked per event was
/// coloured from the split onward; `Node.js` is a name, not a file.
#[test]
fn prose_marks_a_path_split_across_text_events_whole() -> TestResult {
    let theme = theme();
    let lines = yi_tui::markdown::render(
        "Config lives in ~/.config/yi/keys.toml and app/[id]/page.tsx; install Node.js first.",
        100,
        &theme,
    );
    let spans: Vec<&Span<'_>> = lines.iter().flat_map(|l| &l.spans).collect();
    let hue = |needle: &str| {
        spans
            .iter()
            .find(|s| s.content.as_ref() == needle)
            .map(|s| s.style.fg)
    };
    assert_eq!(
        hue("~/.config/yi/keys.toml"),
        Some(Some(theme.cyan)),
        "{spans:?}"
    );
    assert_eq!(
        hue("app/[id]/page.tsx"),
        Some(Some(theme.cyan)),
        "{spans:?}"
    );
    assert!(
        !spans
            .iter()
            .any(|s| s.content.contains("Node.js") && s.style.fg == Some(theme.cyan)),
        "{spans:?}"
    );
    Ok(())
}

/// A code line flushed without its newline, the live tail of every streaming fence, took
/// prose colouring; a capitalised `.js` file is still a file.
#[test]
fn prose_marking_stays_out_of_code_and_keeps_component_files() -> TestResult {
    let theme = theme();
    let code = yi_tui::markdown::render("```sh\ncat src/main.rs", 80, &theme);
    assert!(
        !code
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| s.content.as_ref() == "src/main.rs" && s.style.fg == Some(theme.cyan)),
        "{code:?}"
    );
    let prose = yi_tui::markdown::render("Open src/App.js, then 001.sql.", 80, &theme);
    for needle in ["src/App.js", "001.sql"] {
        assert!(
            prose
                .iter()
                .flat_map(|l| &l.spans)
                .any(|s| s.content.as_ref() == needle && s.style.fg == Some(theme.cyan)),
            "{needle}: {prose:?}"
        );
    }
    Ok(())
}

/// A pipe-less line under a table's rows is still a row; a centred rule is still a rule.
#[test]
fn a_table_is_found_by_every_rule_spelling_and_ends_where_markdown_ends_it() -> TestResult {
    let mut centred = "Here.\n\nname | value\n:---: | :---:\n".to_owned();
    for index in 0..30 {
        centred.push_str(&format!("| x{index} | y{index} |\n"));
    }
    let mut continued = "Here.\n\n| a | b |\n| --- | --- |\n| x | y |\n".to_owned();
    continued.push_str(&"word ".repeat(200));
    continued.push('\n');
    for source in [centred, continued] {
        let mut app = streamed(&source);
        let committed: Vec<String> = app.take_commits().iter().map(flat).collect();
        assert!(
            !committed
                .iter()
                .any(|line| line.contains("| ") || line.contains(":---:")),
            "{committed:?}"
        );
        assert!(
            committed
                .iter()
                .filter(|line| line.contains("word"))
                .all(|line| line.contains('│')),
            "{committed:?}"
        );
    }
    Ok(())
}

/// Dies with a draft other users can read and a predictable name: a link planted at
/// `yi-compose-<pid>.md` on a shared temp directory had the draft written through it.
#[test]
fn the_compose_draft_is_private_new_and_never_written_through_a_link() -> TestResult {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("yi-compose-draft")?;
    let sentinel = dir.join("sentinel");
    std::fs::write(&sentinel, "keep")?;
    let planted = dir.join(format!("yi-compose-{}.md", std::process::id()));
    std::os::unix::fs::symlink(&sentinel, &planted)?;
    let (first, mut file) = yi_tui::editor::draft_file(&dir)?;
    file.write_all(b"the draft")?;
    let (second, _) = yi_tui::editor::draft_file(&dir)?;
    assert_eq!(std::fs::read_to_string(&sentinel)?, "keep");
    assert_eq!(std::fs::read_to_string(&first)?, "the draft");
    assert_ne!(first, second, "every call makes a new file");
    let mode = std::fs::metadata(&first)?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the draft is the user's alone: {mode:o}");
    Ok(())
}
