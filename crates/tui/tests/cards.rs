use crate::common;

use crate::common::flat_trimmed as flat;
use std::error::Error;

use ratatui::style::Modifier;
use serde_json::json;
use yi_tui::app::{App, TuiOptions};
use yi_tui::cell::{Cell, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_tui::tree::{TreeFilter, TreeView};
use yi_types::event::{AgentEvent, ToolResult};
use yi_types::message::{AgentMessage, Content, Cost, StopReason, Usage};

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn app() -> App {
    App::new(
        TuiOptions {
            session_name: "cards".to_owned(),
            ..common::options()
        },
        theme(),
        default_keymap(),
        80,
    )
}

fn ran(app: &mut App, id: &str, text: &str, is_error: bool) {
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: id.to_owned(),
        tool_name: "bash".to_owned(),
        args: json!({ "command": "grid scope" }),
    });
    common::tool_ended(app, (id, "bash"), text, is_error, serde_json::Value::Null);
}

/// The verbose body of one bash call, rendered at 80 columns.
fn verbose_rows(text: &str) -> Vec<String> {
    let mut app = app();
    ran(&mut app, "c1", text, false);
    app.cycle_mode();
    assert_eq!(app.mode(), TranscriptMode::Verbose);
    flat(&app.reflowed(80))
}

#[test]
fn palette_maps_tokens_and_headings() -> TestResult {
    let theme = theme();
    let lines = yi_tui::markdown::render("# Title\n\nsome `code` here", 40, &theme);
    let title = lines
        .iter()
        .find(|l| l.spans.iter().any(|s| s.content.contains("Title")))
        .ok_or("no heading row")?;
    assert_eq!(title.spans[0].style.fg, Some(theme.accent));
    let code = lines
        .iter()
        .flat_map(|l| &l.spans)
        .find(|s| s.content.as_ref() == "code")
        .ok_or("no inline code span")?;
    assert_eq!(code.style.fg, Some(theme.orange));
    let ansi = Theme::new(ColorTier::Ansi16, false);
    assert_eq!(ansi.magenta, ratatui::style::Color::Magenta);
    Ok(())
}

#[test]
fn a_thought_folds_to_a_dim_count_and_carries_no_glyph() -> TestResult {
    let theme = theme();
    let cell = Cell::Thought {
        markdown: "one line".to_owned(),
        took: Some(24_000),
    };
    for mode in [TranscriptMode::Normal, TranscriptMode::Thinking] {
        let lines = cell.lines(80, &theme, mode, 0);
        assert_eq!(lines.len(), 1, "{mode:?}: one row");
        let italic = (lines.iter().flat_map(|line| &line.spans))
            .any(|span| span.style.add_modifier.contains(Modifier::ITALIC));
        assert!(!italic, "{mode:?}: no italic prose row");
        let row = flat(&lines).join("\n");
        assert_eq!(
            row, "  ∴ thought · 24s · 8 chars",
            "{mode:?}: the measure and no rule"
        );
    }
    let open = flat(&cell.lines(80, &theme, TranscriptMode::Verbose, 0)).join("\n");
    assert!(!open.contains('∴'), "{open}");
    assert!(open.contains("one line"), "{open}");
    Ok(())
}

#[test]
fn user_rows_carry_the_bar_and_no_caret() -> TestResult {
    let theme = theme();
    let prompt = "x".repeat(76);
    let cell = Cell::User {
        text: prompt.clone(),
    };
    let rows = flat(&cell.lines(80, &theme, TranscriptMode::Normal, 0));
    assert_eq!(rows.len(), 3, "blank, prompt, blank: {rows:?}");
    assert_eq!(rows[1], format!("┃   {prompt}"));
    assert!(!rows.iter().any(|r| r.contains('›')), "{rows:?}");
    Ok(())
}

#[test]
fn a_tool_only_assistant_entry_summarizes_its_calls() -> TestResult {
    let mut arguments = serde_json::Map::new();
    arguments.insert("command".to_owned(), json!("grid roots; echo ---"));
    let entries = vec![yi_types::entry::Entry::Message {
        id: "a1".to_owned(),
        message: AgentMessage::Assistant {
            content: vec![Content::ToolCall {
                id: "t1".to_owned(),
                name: "bash".to_owned(),
                arguments,
                thought_signature: None,
                namespace: None,
            }],
            api: "faux".to_owned(),
            provider: "faux".to_owned(),
            model: "faux-1".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: Usage::zero(),
            stop_reason: StopReason::ToolUse,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 0,
        },
        terminate: None,
        parent_id: None,
        seq: 1,
        timestamp: 0,
    }];
    let view = TreeView::new(&entries, Some("a1"), TreeFilter::Default);
    let rows = flat(&view.lines(80, &theme(), 10));
    assert!(
        rows.iter()
            .any(|r| r.contains("⚙ bash grid roots; echo ---")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.contains("(no content)")), "{rows:?}");
    Ok(())
}

fn counted(lines: usize) -> String {
    let lines: Vec<String> = (1..=lines).map(|n| format!("line {n}")).collect();
    lines.join("\n")
}

/// The rows under the first card's rail, folded and then opened by a press on it.
fn pressed(text: &str, details: serde_json::Value) -> (Vec<String>, Vec<String>) {
    let mut app = app();
    common::tool_ended(&mut app, ("c1", "bash"), text, false, details);
    let body = |app: &App| {
        let rows = flat(&app.reflowed(10_000));
        let body = rows.iter().filter_map(|row| row.trim().strip_prefix("│ "));
        body.map(str::to_owned).collect::<Vec<_>>()
    };
    let folded = body(&app);
    app.toggle_open(0);
    (folded, body(&app))
}

/// Dies on a card that kept only the tool's picks, so a press found nothing more to show, and on
/// an opened card that drew its first line as a summary above the same line.
#[test]
fn a_pressed_card_shows_every_line_once_past_the_tools_picks() {
    let text = counted(130);
    let picks = json!({ "exitCode": 0, "card": { "windows": [
        { "gap": 0, "lines": ["line 1", "line 2"] },
        { "gap": 126, "lines": ["line 129", "line 130"] },
    ], "tail": 0 } });
    let whole: Vec<&str> = text.lines().collect();
    let (folded, opened) = pressed(&text, picks);
    assert_eq!(
        folded,
        [
            "line 1",
            "line 2",
            "… 126 more lines",
            "line 129",
            "line 130"
        ]
    );
    assert_eq!(opened, whole);
    let (folded, opened) = pressed(&text, serde_json::Value::Null);
    assert_eq!(folded.last().map(String::as_str), Some("… 126 more lines"));
    assert_eq!(opened, whole);
    let (_, opened) = pressed("\nfirst\nsecond", serde_json::Value::Null);
    assert_eq!(opened.iter().filter(|row| *row == "first").count(), 1);
}

#[test]
fn an_opened_card_counts_what_it_drops_only_past_six_thousand_lines() {
    let (_, opened) = pressed(&counted(6_000), serde_json::Value::Null);
    assert_eq!(opened.len(), 6_000);
    let (folded, opened) = pressed(&counted(6_001), serde_json::Value::Null);
    assert_eq!(
        opened.get(4_000).map(String::as_str),
        Some("… 1 more lines")
    );
    assert_eq!(folded.last().map(String::as_str), Some("… 5997 more lines"));
}

#[test]
fn a_json_blob_is_pretty_printed_before_capping() -> TestResult {
    let rows = verbose_rows(r#"{"a":1,"b":{"c":2}}"#);
    assert!(rows.iter().any(|r| r.contains("\"a\": 1")), "{rows:?}");
    Ok(())
}

#[test]
fn an_over_wide_line_folds_to_its_cards_rows_and_names_what_it_hid() -> TestResult {
    let mut app = app();
    ran(&mut app, "c1", &"x".repeat(600), false);
    let rows = flat(&app.reflowed(80));
    assert_eq!(
        rows.iter().filter(|r| r.contains("xxxx")).count(),
        4,
        "the digest repeats the body row, so one line folds: {rows:?}"
    );
    assert_eq!(
        rows.iter()
            .filter(|r| r.contains("… 4 of 9 rows, 1 KB"))
            .count(),
        1,
        "{rows:?}"
    );
    let mut app = self::app();
    ran(&mut app, "c1", &"x".repeat(280), false);
    let rows = flat(&app.reflowed(80));
    assert!(!rows.iter().any(|r| r.contains(" rows, ")), "{rows:?}");
    Ok(())
}

#[test]
fn a_verbose_card_shows_a_long_line_whole() -> TestResult {
    let rows = verbose_rows(&format!("{} tail", "x".repeat(600)));
    assert!(
        rows.iter().any(|r| r.trim_end().ends_with("tail")),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn a_failed_calls_reason_is_not_folded_to_two_rows() -> TestResult {
    let mut app = app();
    ran(&mut app, "c1", &format!("{} tail", "e".repeat(600)), true);
    let rows = flat(&app.reflowed(80));
    assert!(
        rows.iter().any(|r| r.trim_end().ends_with("tail")),
        "{rows:?}"
    );
    Ok(())
}

#[test]
fn a_failed_calls_collapsed_rows_fold_to_the_rows_its_card_has_left() -> TestResult {
    let mut app = app();
    ran(&mut app, "c1", &format!("boom\n{}", "e".repeat(600)), true);
    let rows = flat(&app.reflowed(80));
    assert_eq!(
        rows.iter().filter(|r| r.contains("eee")).count(),
        7,
        "the row after `boom` takes the seven rows a failed card of eight has left: {rows:?}"
    );
    assert!(rows.iter().any(|r| r.contains("… 7 of 9")), "{rows:?}");
    Ok(())
}

#[test]
fn an_oversized_blob_skips_pretty_printing() -> TestResult {
    let blob = format!("{{\"a\":\"{}\"}}", "y".repeat(300 * 1024));
    let rows = verbose_rows(&blob);
    assert!(!rows.iter().any(|r| r.contains("\"a\": ")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains(" rows, 301 KB")), "{rows:?}");
    Ok(())
}

#[test]
fn a_turn_ends_with_a_dim_footer() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    ran(&mut app, "c1", "ok", false);
    let zero = serde_json::Number::from(0);
    app.reduce_agent(AgentEvent::MessageEnd {
        message: AgentMessage::Assistant {
            content: vec![Content::Text {
                text: "done".to_owned(),
                text_signature: None,
            }],
            api: "faux".to_owned(),
            provider: "faux".to_owned(),
            model: "faux-1".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: Usage {
                input: 1100,
                output: 620,
                cache_read: 2000,
                cache_write: 0,
                cache_write1h: None,
                reasoning: None,
                total_tokens: 3720,
                cost: Cost {
                    input: zero.clone(),
                    output: zero.clone(),
                    cache_read: zero.clone(),
                    cache_write: zero.clone(),
                    total: zero,
                },
                unknown: false,
            },
            stop_reason: StopReason::Stop,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 0,
        },
    });
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let rows = flat(&app.take_commits());
    let last = rows.last().ok_or("no rows")?;
    let footer = receipt(last).ok_or_else(|| format!("no receipt rule last: {rows:?}"))?;
    assert!(footer.starts_with("ran 1 · "), "{footer}");
    assert!(footer.contains("3K in / 620 out · 64% cached"), "{footer}");
    assert!(last.starts_with('─'), "the receipt is a rule: {last}");
    Ok(())
}

/// C5: past the first request a read is expected, so a turn that read nothing says `0% cached`;
/// the first request of a conversation has nothing to read and says nothing.
#[test]
fn a_total_miss_after_the_first_request_shows_zero_cached() -> TestResult {
    let footer = |requests: usize| -> Result<String, Box<dyn std::error::Error>> {
        let mut app = app();
        app.reduce_agent(AgentEvent::AgentStart);
        for _ in 0..requests {
            let message: AgentMessage = serde_json::from_value(serde_json::json!({
                "role": "assistant", "content": [], "api": "faux", "provider": "faux",
                "model": "faux-1", "stopReason": "stop", "timestamp": 0,
                "usage": {"input": 30000, "output": 500, "cacheRead": 0, "cacheWrite": 0,
                    "totalTokens": 30500, "cost": {"input": 0, "output": 0, "cacheRead": 0,
                    "cacheWrite": 0, "total": 0}},
            }))?;
            app.reduce_agent(AgentEvent::MessageEnd { message });
        }
        app.reduce_agent(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        });
        let rows = flat(&app.take_commits());
        Ok(rows
            .into_iter()
            .find(|r| r.contains(" in / "))
            .unwrap_or_default())
    };
    let first = footer(1)?;
    assert!(!first.contains("cached"), "{first}");
    let second = footer(2)?;
    assert!(second.contains("60K in / 1K out · 0% cached"), "{second}");
    Ok(())
}

/// Dies with `model 100%`: the model's share of wall time read like a cache rate, and the owner
/// asked whether it was one. The footer times the model instead, and its only percentage is
/// the cache rate.
#[test]
fn a_turn_footer_times_the_model_and_its_only_percentage_is_the_cache_rate() -> TestResult {
    let reply = || -> Result<AgentMessage, serde_json::Error> {
        serde_json::from_value(json!({
            "role": "assistant", "content": [], "api": "openai-completions",
            "provider": "openrouter", "model": "anthropic/claude-opus-5.5",
            "stopReason": "stop", "timestamp": 0,
            "usage": {"input": 5000, "output": 200, "cacheRead": 0, "cacheWrite": 0,
                "totalTokens": 5200, "cost": {"input": 0, "output": 0, "cacheRead": 0,
                "cacheWrite": 0, "total": 0}},
        }))
    };
    let footer = |tools: bool| -> Result<String, Box<dyn Error>> {
        let mut app = app();
        app.reduce_agent(AgentEvent::AgentStart);
        for call in 0..2 {
            app.reduce_agent(AgentEvent::MessageStart { message: reply()? });
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.reduce_agent(AgentEvent::MessageEnd { message: reply()? });
            if tools && call == 0 {
                ran(&mut app, "c1", "ok", false);
            }
        }
        app.reduce_agent(AgentEvent::AgentEnd {
            messages: Vec::new(),
            reason: None,
        });
        Ok(footer_of(&mut app)?)
    };
    let with_tools = footer(true)?;
    assert!(with_tools.contains(" (model "), "{with_tools}");
    assert!(with_tools.contains(" · 0% cached"), "{with_tools}");
    assert_eq!(with_tools.matches('%').count(), 1, "{with_tools}");
    let talk = footer(false)?;
    assert!(!talk.contains("model"), "all of it was model time: {talk}");
    Ok(())
}

/// Three pointers in one turn landed as three padded blocks, one of them bare:
/// injected text takes one shape, and a run of it is one block.
#[test]
fn injected_text_takes_one_callout_shape_and_a_run_is_one_block() -> TestResult {
    use yi_tui::history::History;

    let theme = theme();
    let mut history = History::default();
    history.retain(Cell::Advisory {
        source: "reminder".to_owned(),
        text: "Relevant: skill://plan".to_owned(),
    });
    history.retain(Cell::Advisory {
        source: "reminder".to_owned(),
        text: "Relevant: skill://verify".to_owned(),
    });
    let rows = flat(&History::replay(
        &history,
        80,
        &theme,
        TranscriptMode::Thinking,
        100,
    ));
    assert_eq!(
        rows,
        vec![
            "    » reminder Relevant: skill://plan",
            "               Relevant: skill://verify",
        ]
    );
    let notice = Cell::Notice {
        text: "This task has outgrown one-shot handling; write the plan now.".to_owned(),
    };
    assert_eq!(
        flat(&notice.lines(80, &theme, TranscriptMode::Thinking, 0)),
        vec!["    · This task has outgrown one-shot handling; write the plan now."]
    );
    Ok(())
}

/// One yellow flag marked a refused start, a provider error, a failed install and a held call
/// alike, and painted a long git message yellow from end to end.
#[test]
fn a_notice_wears_the_mark_and_colour_of_its_kind() -> TestResult {
    let theme = theme();
    let said = |source: &str, text: &str| Cell::Advisory {
        source: source.to_owned(),
        text: text.to_owned(),
    };
    let refused = Cell::Notice {
        text: "the session could not start: lane: git worktree add -q --lock -B yi/01a22b49 /Users/j/.yi/lanes/8/2 exited 128: fatal: 'yi/01a22b49' is already used by worktree at\n'/Users/j/.yi/lanes/8/24'\n [refusal:lane]".to_owned(),
    };
    let hold = "<advisory severity=\"hold\" guidance=\"ask\">pending bash call is irreversible.</advisory>";
    let cells = [
        (
            refused,
            "  ▌ ⊘ refused  the session could not start: lane:",
            theme.orange,
        ),
        (
            said("provider", "Overloaded"),
            "  ▌ ✕ provider Overloaded",
            theme.error,
        ),
        (
            said("kernel", "default packages (numpy) failed to install"),
            "  ▌ ▲ kernel   default packages",
            theme.warning,
        ),
        (
            said("advisory", hold),
            "  ▌ ? advisory pending bash call is irreversible.",
            theme.teal,
        ),
    ];
    let mut hues = Vec::new();
    for (cell, head, hue) in cells {
        let lines = cell.lines(100, &theme, TranscriptMode::Thinking, 0);
        let rows = flat(&lines);
        assert!(
            rows.first().is_some_and(|row| row.starts_with(head)),
            "{rows:#?}"
        );
        let spans: Vec<_> = lines.iter().flat_map(|line| &line.spans).collect();
        let mark = spans
            .iter()
            .find(|span| span.content.contains(['⊘', '✕', '▲', '?']));
        assert_eq!(mark.and_then(|span| span.style.fg), Some(hue), "{rows:#?}");
        let said = spans.iter().find(|span| {
            span.content.contains("could not start")
                || span.content.contains("Overloaded")
                || span.content.contains("default packages")
                || span.content.contains("irreversible")
        });
        assert_eq!(
            said.and_then(|span| span.style.fg),
            Some(theme.text),
            "{rows:#?}"
        );
        assert!(!hues.contains(&hue), "two kinds share {hue:?}");
        hues.push(hue);
        let tagged = rows
            .iter()
            .any(|row| row.trim_end().ends_with(" lane") || row.trim_end().ends_with(" hold"));
        let wants = head.contains("refused") || head.contains('?');
        assert!(
            tagged == wants && rows.iter().all(|row| !row.contains("[refusal:")),
            "{rows:#?}"
        );
    }
    Ok(())
}

/// Dies with a mail body losing its `<...>` text: every injected cell was stripped of markup, so a
/// review comment about `Vec<String>` read `return Vec, not &[String]`. Only the envelope's own
/// element (`present` in the runtime's mail.rs), the wrapper rows of a reap or goal prompt and an
/// advisory's tags are structure.
#[test]
fn a_mail_body_keeps_its_angle_brackets_and_an_advisory_loses_only_its_tags() -> TestResult {
    let theme = theme();
    let mail = Cell::Advisory {
        source: "mail alice → bob".to_owned(),
        text: "<agent_message from=\"alice\">\nreturn Vec<String>, not &[String]\n</agent_message>"
            .to_owned(),
    };
    assert_eq!(
        flat(&mail.lines(80, &theme, TranscriptMode::Thinking, 0)),
        vec!["    » mail alice → bob return Vec<String>, not &[String]"]
    );
    // The wrappers `reap` (mailbox.rs) and a goal prompt (goal/prompts/budget_limit.md) put round
    // their bodies are structure like the envelope's, whatever source names the cell.
    let reap = Cell::Advisory {
        source: "reap".to_owned(),
        text: "<reaped_child from=\"r1\">\nWrote a.py and ran the test.\n</reaped_child>"
            .to_owned(),
    };
    assert_eq!(
        flat(&reap.lines(80, &theme, TranscriptMode::Thinking, 0)),
        vec!["    » reap     Wrote a.py and ran the test."]
    );
    let goal = Cell::Advisory {
        source: "goal_prompt".to_owned(),
        text: "The goal has reached its token budget.\n\n<untrusted_objective>\nfinish the port\n</untrusted_objective>\n\nBudget:\n- Tokens used: 5"
            .to_owned(),
    };
    assert_eq!(
        flat(&goal.lines(80, &theme, TranscriptMode::Thinking, 0)),
        vec![
            "    » goal     The goal has reached its token budget.",
            "               finish the port",
            "               Budget:",
            "               - Tokens used: 5",
        ]
    );
    let advisory = Cell::Advisory {
        source: "advisory".to_owned(),
        text: "<advisory severity=\"note\" guidance=\"weigh\">pending bash call is irreversible.</advisory>"
            .to_owned(),
    };
    assert_eq!(
        flat(&advisory.lines(80, &theme, TranscriptMode::Thinking, 0)),
        vec!["    · advisory pending bash call is irreversible."]
    );
    Ok(())
}

/// Dies with "3 tools" for a turn that read, edited and ran: the receipt now says which work
/// the turn did and how much of its time the model took.
#[test]
fn a_turn_receipt_names_its_kinds_of_work_and_the_model_time() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    let reply = || AgentMessage::Assistant {
        content: Vec::new(),
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        model: "faux-1".to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: Usage::zero(),
        stop_reason: StopReason::Stop,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    };
    app.reduce_agent(AgentEvent::MessageStart { message: reply() });
    std::thread::sleep(std::time::Duration::from_millis(20));
    app.reduce_agent(AgentEvent::MessageEnd { message: reply() });
    for (id, name) in [
        ("c1", "read"),
        ("c2", "todo"),
        ("c3", "edit"),
        ("c5", "web_search"),
    ] {
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: id.to_owned(),
            tool_name: name.to_owned(),
            args: json!({ "path": "src/lib.rs" }),
        });
        app.reduce_agent(AgentEvent::ToolExecutionEnd {
            tool_call_id: id.to_owned(),
            tool_name: name.to_owned(),
            result: ToolResult {
                content: Vec::new(),
                details: serde_json::Value::Null,
                usage: None,
                added_tool_names: None,
                terminate: None,
            },
            is_error: false,
        });
    }
    ran(&mut app, "c4", "ok", false);
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let rows = flat(&app.take_commits());
    let footer = rows
        .iter()
        .find_map(|r| receipt(r))
        .ok_or_else(|| format!("no footer: {rows:?}"))?;
    assert!(
        footer.starts_with("read 1 · edited 1 · searched 1 · ran 1 · "),
        "{footer}"
    );
    assert!(footer.contains(" (model "), "{footer}");
    Ok(())
}

/// The text a receipt rule carries at its right end: `──── ran 1 · 43ms ──`. A thought's `∴`
/// note, a step's `✓` close and the answer's titled rule are other rules.
fn receipt(row: &str) -> Option<&str> {
    let note = row.trim_start_matches('─').strip_prefix(' ')?;
    let note = note.strip_suffix(" ──")?;
    let other = note.contains('─') || note.starts_with('∴') || note.starts_with('✓');
    (!other).then_some(note)
}

fn footer_of(app: &mut App) -> Result<String, String> {
    flat(&app.take_commits())
        .iter()
        .find_map(|row| receipt(row).map(str::to_owned))
        .ok_or_else(|| "no footer".to_owned())
}

/// Dies with a turn's receipt counting todos a past turn closed, and with a turn that only
/// moved its list reading "1 tool", a count the receipt's own kinds leave out.
#[test]
fn a_receipt_counts_only_the_todos_its_turn_closed_and_no_list_calls() -> TestResult {
    let claim = |label: &str| yi_types::todo::Claim {
        label: label.to_owned(),
        observed: None,
    };
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.sync_port(Some(&crate::common::ListPort {
        claims: Some(vec![claim("write the report")]),
        ..Default::default()
    }));
    ran(&mut app, "c1", "ok", false);
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let first = footer_of(&mut app)?;
    assert!(first.contains(" · 0 checked, 1 unchecked"), "{first}");
    let listed = |app: &mut App, id: &str| {
        app.reduce_agent(AgentEvent::ToolExecutionStart {
            tool_call_id: id.to_owned(),
            tool_name: "todo".to_owned(),
            args: json!({"op": "view"}),
        });
        app.reduce_agent(AgentEvent::ToolExecutionEnd {
            tool_call_id: id.to_owned(),
            tool_name: "todo".to_owned(),
            result: ToolResult {
                content: Vec::new(),
                details: serde_json::Value::Null,
                usage: None,
                added_tool_names: None,
                terminate: None,
            },
            is_error: false,
        });
    };
    app.reduce_agent(AgentEvent::AgentStart);
    listed(&mut app, "c2");
    ran(&mut app, "c3", "ok", false);
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let second = footer_of(&mut app)?;
    assert!(second.starts_with("ran 1 · "), "{second}");
    assert!(!second.contains("checked"), "{second}");
    app.reduce_agent(AgentEvent::AgentStart);
    listed(&mut app, "c4");
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let third = footer_of(&mut app);
    assert!(
        third.as_ref().is_err(),
        "a list-only turn used no tool: {third:?}"
    );
    Ok(())
}

/// The loop retries a stream that died before saying anything, so a 402 ends two turns
/// with the same words; the transcript says them once.
#[test]
fn a_retried_stream_error_draws_one_notice() {
    let failed = || AgentEvent::MessageEnd {
        message: AgentMessage::Assistant {
            content: Vec::new(),
            api: "faux".to_owned(),
            provider: "faux".to_owned(),
            model: "faux-1".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: Usage::zero(),
            stop_reason: StopReason::Error,
            deferred: None,
            error_message: Some("HTTP 402: in-flight budget exhausted".to_owned()),
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 0,
        },
    };
    let mut app = app();
    app.reduce_agent(failed());
    app.reduce_agent(failed());
    let rows = flat(&app.reflowed(80));
    let said = rows.iter().filter(|r| r.contains("HTTP 402")).count();
    assert_eq!(said, 1, "{rows:?}");
}

/// Dies with a receipt that stops reading as the turn's closing rule: a note as wide as the
/// row left no rule ahead of it, so the row began with a space and was drawn as plain text.
#[test]
fn a_receipt_wider_than_the_row_is_still_a_rule() -> TestResult {
    let wide = "read 1 · edited 1 · searched 1 · ran 1 · 293ms (model 25ms) · 0 in / 0 out";
    let cell = Cell::Section(yi_tui::section::Mark::Receipt(wide.to_owned()));
    for width in [40, wide.chars().count(), wide.chars().count() + 5] {
        let rows = flat(&cell.lines(width, &theme(), TranscriptMode::Normal, 0));
        let [row] = rows.as_slice() else {
            return Err(format!("one row at {width}: {rows:?}").into());
        };
        assert!(
            row.starts_with("─ ") && row.contains(wide),
            "at {width}: {row:?}"
        );
    }
    Ok(())
}
