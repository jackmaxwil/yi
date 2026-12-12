//! What the turn is held up by, and the call the model is still writing, drawn as they happen.
use crate::common;
use crate::common::flat_trimmed;

use std::error::Error;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use yi_orb::OrbState;
use yi_tui::app::{App, TuiOptions};
use yi_tui::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_types::event::{AgentEvent, AssistantMessageEvent, Wait};
use yi_types::message::{AgentMessage, Attribution, HostSource, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn running() -> App {
    let mut app = App::new(
        TuiOptions {
            session_name: "waits".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        80,
    );
    app.reduce_agent(AgentEvent::AgentStart);
    app
}

fn screen(app: &mut App) -> String {
    let area = Rect::new(0, 0, 80, 20);
    let mut buffer = Buffer::empty(area);
    let _ = yi_tui::render::paint_pane(app, None, &mut buffer, area, &mut 0);
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn update(event: AssistantMessageEvent) -> AgentEvent {
    AgentEvent::MessageUpdate {
        assistant_message_event: event,
    }
}

/// Dies with a manual `/compact` silent: the session reports the wait, but with no turn running
/// the screen drew nothing until the compaction finished.
#[test]
fn a_manual_compact_draws_its_working_line_with_no_turn_running() -> TestResult {
    let mut app = App::new(
        TuiOptions {
            session_name: "waits".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        80,
    );
    assert!(!app.is_running(), "the case under test has no turn");
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::Compaction { tokens: 103_212 }),
    });
    assert_eq!(app.orb_state(), Some(OrbState::Condensing));
    assert!(app.animating(), "the elapsed seconds never tick");
    let shown = screen(&mut app);
    assert!(
        !shown.contains("[esc]"),
        "the row offered an interrupt no key can perform off a turn"
    );
    assert!(shown.contains("Condensing · 103K tokens · 0 s"), "{shown}");
    app.reduce_agent(AgentEvent::Wait { wait: None });
    assert_eq!(app.orb_state(), None);
    let shown = screen(&mut app);
    assert!(!shown.contains("Condensing"), "{shown}");
    Ok(())
}

/// Dies with the tab title counting a manual compaction from the turn before it: nine minutes of
/// the last turn would pass for the compaction's own first second.
#[test]
fn a_manual_compaction_times_the_tab_title_from_its_own_start() -> TestResult {
    let mut app = App::new(
        TuiOptions {
            session_name: "waits".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        80,
    );
    app.set_clock(yi_tui::motion::Clock::Fixed(Instant::now()));
    app.advance_clock(Duration::from_millis(250));
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::Compaction { tokens: 1 }),
    });
    let title = app.refresh_title().unwrap_or_default();
    assert!(
        title.contains('◌'),
        "the title counted the turn before it: {title}"
    );
    app.advance_clock(Duration::from_millis(250));
    let title = app.refresh_title().unwrap_or_default();
    assert!(title.contains('◍'), "{title}");
    Ok(())
}

/// "Working…" or "Waiting…", however long they held the turn.
#[test]
fn each_wait_names_its_cause_and_puts_its_own_state_on_the_orb() -> TestResult {
    let mut app = running();
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::Retry {
            attempt: 1,
            of: 3,
            delay_ms: 6_000,
            cause: "HTTP 429".to_owned(),
        }),
    });
    assert_eq!(app.orb_state(), Some(OrbState::Stalled));
    let shown = screen(&mut app);
    assert!(
        shown.contains("Retrying · faux HTTP 429 · 1 of 3 in 6 s"),
        "{shown}"
    );
    app.reduce_agent(update(AssistantMessageEvent::TextStart {
        content_index: 0,
    }));
    assert_ne!(
        app.orb_state(),
        Some(OrbState::Stalled),
        "the stream resumed"
    );
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::Compaction { tokens: 103_212 }),
    });
    assert_eq!(app.orb_state(), Some(OrbState::Condensing));
    let shown = screen(&mut app);
    assert!(shown.contains("Condensing · 103K tokens · 0 s"), "{shown}");
    app.reduce_agent(AgentEvent::Wait {
        wait: Some(Wait::KernelBoot {
            step: "installing the kernel's packages".to_owned(),
        }),
    });
    assert_eq!(app.orb_state(), Some(OrbState::KernelBoot));
    let shown = screen(&mut app);
    assert!(
        shown.contains("Starting the kernel · installing the kernel's packages"),
        "{shown}"
    );
    app.reduce_agent(AgentEvent::Wait { wait: None });
    assert_ne!(app.orb_state(), Some(OrbState::KernelBoot));
    Ok(())
}

/// Dies with the arguments dropped until the call ended: a file the model spent 87 s writing
/// drew nothing until it was whole.
#[test]
fn a_tool_call_draws_while_its_arguments_stream() -> TestResult {
    let mut app = running();
    app.reduce_agent(update(AssistantMessageEvent::ToolCallStart {
        content_index: 0,
        name: Some("write".to_owned()),
    }));
    app.reduce_agent(update(AssistantMessageEvent::ToolCallDelta {
        content_index: 0,
        delta: r##"{"path": "docs/plan.md", "content": "# Plan\nfirst step\nsecond st"##.to_owned(),
    }));
    assert_eq!(app.orb_state(), Some(OrbState::Editing));
    let shown = screen(&mut app);
    for needle in ["docs/plan.md", "first step", "second st", "3 lines so far"] {
        assert!(shown.contains(needle), "lacks {needle:?}:\n{shown}");
    }
    Ok(())
}

/// Dies with a failed install flashed on the working row and gone: every boot line became
/// the wait's step, so the warning a person must act on lasted until the next line.
#[test]
fn a_boot_warning_outlives_the_boot_wait() -> TestResult {
    let mut app = running();
    let warning = "Warning: default packages (numpy) failed to install: pip exited 1";
    for step in [warning, "✓ ready"] {
        app.reduce_agent(AgentEvent::Wait {
            wait: Some(Wait::KernelBoot {
                step: step.to_owned(),
            }),
        });
    }
    app.reduce_agent(AgentEvent::Wait { wait: None });
    let rows: Vec<String> = flat_trimmed(&app.take_commits());
    assert!(
        rows.iter()
            .any(|row| row
                == "  ▌ ▲ kernel   default packages (numpy) failed to install: pip exited 1"),
        "{rows:#?}"
    );
    assert!(rows.iter().all(|row| !row.contains("✓ ready")), "{rows:#?}");
    Ok(())
}

fn called(app: &mut App, id: &str, args: Value) {
    called_as(app, "bash", id, args);
}

fn called_as(app: &mut App, tool: &str, id: &str, args: Value) {
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: id.to_owned(),
        tool_name: tool.to_owned(),
        args,
    });
}

fn answered(app: &mut App, id: &str, text: &str, details: Value, is_error: bool) -> Vec<String> {
    answered_as(app, "bash", id, text, details, is_error)
}

fn answered_as(
    app: &mut App,
    tool: &str,
    id: &str,
    text: &str,
    details: Value,
    is_error: bool,
) -> Vec<String> {
    common::tool_ended(app, (id, tool), text, is_error, details);
    flat_trimmed(&app.take_commits())
}

/// The title row of a wait card: its mark and subject on the left, its standing on the right.
fn titled(rows: &[String], left: &str, right: &str) -> bool {
    rows.iter()
        .any(|row| row.starts_with(left) && row.ends_with(right))
}

/// What `jobs::backgrounded_output` writes for a command its session owns, with a tail.
const BECAME: &str = "[still running after 60s: now job 26, killed 600s after it started (timeout_secs) or by an interrupt (Esc, the deadline). Its result reaches you on its own when it exits, starting your next turn: end the turn rather than sleep or poll; bash job=26 wait=<s> waits for it now.]\ncargo fmt --all --check\ncargo clippy --workspace --all-targets -- -D warnings\n    Checking yi-tui v0.2.0";

fn became(app: &mut App) -> Vec<String> {
    let args = json!({ "command": "just check", "wait": 60, "timeout_secs": 600 });
    called(app, "c1", args);
    let details = json!({ "job": 26, "backgrounded": true, "timeoutSecs": 600, "afterMs": 60_000 });
    answered(app, "c1", BECAME, details, false)
}

/// Dies with a long command read as unrelated cards: the one that became a job showed the
/// model's instructions as its result, and the wait on it said only `$ Bash`.
#[test]
fn a_job_is_one_subject_from_its_command_through_the_wait_to_its_exit() -> TestResult {
    let mut app = running();
    app.set_clock(yi_tui::motion::Clock::Fixed(Instant::now()));
    let rows = became(&mut app);
    assert!(
        titled(&rows, "── ◷ just check ─", "─ job 26 · in the background"),
        "{rows:#?}"
    );
    let bar = rows.iter().find(|row| row.starts_with("   ━"));
    assert!(
        bar.is_some_and(|bar| bar.contains("━●─") && bar.ends_with("  limit 10m")),
        "{rows:#?}"
    );
    for row in ["     1m 0s  became a job", "       Checking yi-tui v0.2.0"] {
        assert!(rows.iter().any(|shown| shown == row), "{row:?}: {rows:#?}");
    }
    assert!(
        rows.iter().all(|row| !row.contains("still running after")),
        "{rows:#?}"
    );
    let wide = rows.first().map_or(0, |title| title.chars().count());
    assert_eq!(rows.last(), Some(&"─".repeat(wide)), "{rows:#?}");

    called(&mut app, "c2", json!({ "job": 26, "wait": 240 }));
    app.advance_clock(Duration::from_secs(12));
    let shown = screen(&mut app);
    let live: Vec<String> = shown.lines().map(|row| row.trim_end().to_owned()).collect();
    assert!(
        titled(&live, "── ◷ just check ─", "  3m 48s left"),
        "{shown}"
    );
    app.advance_clock(Duration::from_secs(27));
    let text = "job 26 finished (exit 1): just check\ncargo fmt --all --check\nerror: 2 files would be reformatted";
    let details = json!({ "job": 26, "exitCode": 1, "externalSource": null });
    let rows = answered(&mut app, "c2", text, details, false);
    assert!(
        titled(&rows, "── ✕ just check ─", "─ job 26 · exit 1 · 39s"),
        "{rows:#?}"
    );
    for row in [
        "       39s  exit 1  while a wait of 4m was open",
        "   error: 2 files would be reformatted",
    ] {
        assert!(rows.iter().any(|shown| shown == row), "{row:?}: {rows:#?}");
    }
    assert!(
        rows.iter().all(|row| !row.contains("finished (exit 1)")),
        "{rows:#?}"
    );
    Ok(())
}

/// The command of job 34 in a session of 2026-11, host and paths renamed: a headline carries the
/// whole command, so its heredoc was drawn as the output of the job that ran it.
const SCRIPT: &str = "ssh -o BatchMode=yes box 'pct exec 110 -- bash -s' <<'EOF'\nset -euo pipefail\nmkdir -p /opt/app/run5\nif [ ! -d /opt/app/venv ]; then\n  python3 -m venv /opt/app/venv\nfi\n. /opt/app/venv/bin/activate\npip install --upgrade pip -q\n\npython3 -c '\nimport torch\nprint(\"torch:\", torch.__version__)\n'\nEOF";

#[test]
fn a_many_line_command_is_never_drawn_as_its_own_result() -> TestResult {
    let mut app = running();
    called(&mut app, "c1", json!({ "command": SCRIPT, "wait": 60 }));
    let details = json!({ "job": 34, "backgrounded": true, "timeoutSecs": 600, "afterMs": 60_000 });
    let became = "[still running after 60s: now job 34, killed 600s after it started (timeout_secs) or by an interrupt (Esc, the deadline). Its result reaches you on its own when it exits, starting your next turn: end the turn rather than sleep or poll; bash job=34 wait=<s> waits for it now.]";
    let rows = answered(&mut app, "c1", became, details, false);
    assert!(
        titled(
            &rows,
            "── ◷ ssh -o BatchMode=yes box",
            "─ job 34 · in the background"
        ),
        "{rows:#?}"
    );
    called(&mut app, "c2", json!({ "wait": 240 }));
    let text = format!("job 34 finished (exit 0): {SCRIPT}\ntorch: 2.14.1+rocm7.2");
    let details = json!({ "job": 34, "exitCode": 0, "externalSource": null });
    let rows = answered(&mut app, "c2", &text, details, false);
    assert!(
        titled(&rows, "── ● ssh -o BatchMode=yes box", "─ job 34 · exit 0"),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row == "   torch: 2.14.1+rocm7.2"),
        "{rows:#?}"
    );
    let body = rows.get(1..).unwrap_or_default();
    assert!(
        body.iter()
            .all(|row| !row.contains("pip install") && !row.contains("import torch")),
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a job's own arrival drawn as a note of raw markup, and with a wait that ended
/// with no exit code looking like one that did.
#[test]
fn a_result_reads_as_how_the_job_stands_however_it_came() -> TestResult {
    let mut app = running();
    app.reduce_agent(AgentEvent::MessageStart {
        message: AgentMessage::User {
            content: UserContent::Text(
                "<async_result job=\"38\">job 38 finished (exit 0): just baseline\nbaselines: 3 moved</async_result>"
                    .to_owned(),
            ),
            timestamp: 0,
            attribution: Attribution::Host(HostSource::Job),
        },
    });
    let rows = flat_trimmed(&app.take_commits());
    assert!(
        titled(
            &rows,
            "── ● just baseline ─",
            "─ job 38 · exit 0 · on its own"
        ),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row == "   baselines: 3 moved"),
        "{rows:#?}"
    );
    assert!(
        rows.iter().all(|row| !row.contains("async_result")),
        "{rows:#?}"
    );
    let cases = [
        (
            "job 7 still running: cargo build\n   Compiling yi-tui v0.2.0",
            json!({ "job": 7, "running": true }),
            false,
            ("── ◷ cargo build ─", "─ job 7 · still running"),
        ),
        (
            "job 7 killed (timeout_secs or an interrupt): cargo build",
            json!({ "job": 7, "exitCode": -1 }),
            true,
            ("── ✕ cargo build ─", "─ job 7 · killed"),
        ),
    ];
    for (at, (text, details, failed, (left, right))) in cases.into_iter().enumerate() {
        let id = format!("w{at}");
        called(&mut app, &id, json!({ "job": 7 }));
        let rows = answered(&mut app, &id, text, details, failed);
        assert!(titled(&rows, left, right), "{rows:#?}");
    }
    Ok(())
}

/// Dies with a finished job measured by the one call that waited on it: a job that ran 1m 39s
/// of its ten minutes read as 39 s of a four-minute wait, and an arrival had no measure at all.
#[test]
fn a_finished_job_is_measured_by_its_own_run_against_its_own_limit() -> TestResult {
    let mut app = running();
    app.set_clock(yi_tui::motion::Clock::Fixed(Instant::now()));
    became(&mut app);
    called(&mut app, "c2", json!({ "job": 26, "wait": 240 }));
    app.advance_clock(Duration::from_secs(39));
    let text = "job 26 finished (exit 1): just check\nerror: 2 files would be reformatted";
    let details =
        json!({ "job": 26, "exitCode": 1, "ranMs": 99_000, "timeoutSecs": 600, "afterMs": 60_000 });
    let rows = answered(&mut app, "c2", text, details, false);
    assert!(
        titled(&rows, "── ✕ just check ─", "─ job 26 · exit 1 · 1m 39s"),
        "{rows:#?}"
    );
    let bar = rows.iter().find(|row| row.starts_with("   ━"));
    let beads = bar.map_or(0, |bar| bar.matches('●').count());
    assert!(
        beads == 2 && bar.is_some_and(|bar| bar.ends_with("  limit 10m")),
        "{rows:#?}"
    );
    for row in [
        "     1m 0s  became a job",
        "    1m 39s  exit 1  while a wait of 4m was open",
    ] {
        assert!(rows.iter().any(|shown| shown == row), "{row:?}: {rows:#?}");
    }
    app.reduce_agent(AgentEvent::MessageStart {
        message: AgentMessage::User {
            content: UserContent::Text(
                "<async_result job=\"38\" ran=\"99s\" limit=\"600s\" after=\"60s\">job 38 finished (exit 0): just baseline\nbaselines: 3 moved</async_result>"
                    .to_owned(),
            ),
            timestamp: 0,
            attribution: Attribution::Host(HostSource::Job),
        },
    });
    let rows = flat_trimmed(&app.take_commits());
    assert!(
        titled(
            &rows,
            "── ● just baseline ─",
            "─ job 38 · exit 0 · 1m 39s · on its own"
        ),
        "{rows:#?}"
    );
    for row in [
        "     1m 0s  became a job",
        "    1m 39s  exit 0  with no wait open",
    ] {
        assert!(rows.iter().any(|shown| shown == row), "{row:?}: {rows:#?}");
    }
    Ok(())
}

/// Dies with a watcher's wake drawn as a callout of `<watcher …>` markup, or not at all: hours
/// of probing ended in nothing a person could read. The record is the shape
/// `clock::wake_message` writes, with the changes of a watch on a pull request's checks.
#[test]
fn a_watchers_wake_is_a_card_of_what_it_saw_and_how_it_ended() -> TestResult {
    let mut app = running();
    let created = 1_796_166_944_303_u64;
    let record = json!({
        "jobId": "watch-2a18f914", "runCount": 55, "nextRunAt": created + 570_000,
        "schedule": { "kind": "interval", "expression": "every 10s", "intervalMs": 10_000 },
        "watcher": {
            "spec": { "probe": "python3 scripts/forge_pr.py pr status 2473", "everyMs": 10_000, "success": "regex:^(?!.*pending)" },
            "lastProbeAt": created + 560_000, "lastProgress": "pending  gate (test)",
            "lastProgressAt": created + 150_000,
            "lastOutput": "success  gate (desktop)\nsuccess  gate (test)",
            "probeCount": 56, "transientErrors": 0, "triggered": "succeeded",
            "triggerReason": "output matched regex:^(?!.*pending)",
            "changes": [
                { "at": created + 1_000, "saw": "pending  gate (lint) · gate (test) · title" },
                { "at": created + 150_000, "saw": "pending  gate (test)" },
            ],
            "changed": 5,
        },
        "createdAt": created, "firedAt": created + 560_000,
    });
    let text = "<watcher job=\"watch-2a18f914\" trigger=\"succeeded\" todo=\"merge\">unblocked todo merge. trigger=succeeded · reason=output matched regex:^(?!.*pending) · elapsed=9m 20s · probes=56</watcher>";
    app.reduce_agent(AgentEvent::MessageEnd {
        message: AgentMessage::Custom {
            custom_type: "heartbeat_prompt".to_owned(),
            content: UserContent::Text(text.to_owned()),
            display: true,
            details: Some(record),
            timestamp: 0,
        },
    });
    let rows = flat_trimmed(&app.take_commits());
    assert!(
        titled(
            &rows,
            "── ● python3 scripts/forge_pr.py pr status 2473 ─",
            "─ met · 9m 20s · 56 probes"
        ),
        "{rows:#?}"
    );
    for row in [
        "   … 3 earlier changes (the watch keeps its latest 2)",
        "        1s  pending  gate (lint) · gate (test) · title",
        "    2m 30s  pending  gate (test)",
        "    9m 20s  met  output matched regex:^(?!.*pending)",
        "   success  gate (test)",
    ] {
        assert!(rows.iter().any(|shown| shown == row), "{row:?}: {rows:#?}");
    }
    assert!(
        rows.iter().all(|row| !row.contains("<watcher")),
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with the `wait` tool drawn as an unknown tool: a line of JSON arguments over the words
/// written for the model. The records are the shapes `WaitTool` writes for each source.
#[test]
fn a_wait_call_is_a_wait_card_whatever_it_waits_on() -> TestResult {
    let mut app = running();
    app.set_clock(yi_tui::motion::Clock::Fixed(Instant::now()));
    became(&mut app);
    called_as(&mut app, "wait", "w1", json!({ "on": "job" }));
    let text = "job 26 still running: just check\n    Checking yi-tui v0.2.0\n[End the turn: the job's result starts your next one.]";
    let details = json!({ "job": 26, "running": true, "ranMs": 72_000, "timeoutSecs": 600, "afterMs": 60_000, "detached": true });
    let rows = answered_as(&mut app, "wait", "w1", text, details, false);
    assert!(
        titled(&rows, "── ◷ just check ─", "─ job 26 · waiting · 1m 12s"),
        "{rows:#?}"
    );
    assert!(
        rows.iter()
            .any(|row| row == "    1m 12s  waiting  the turn ended here"),
        "{rows:#?}"
    );
    assert!(
        rows.iter().all(|row| !row.contains("End the turn")),
        "{rows:#?}"
    );

    let on = "exec://python3 scripts/forge_pr.py pr status 2473?every=10s";
    called_as(&mut app, "wait", "w2", json!({ "on": on, "hold": 300 }));
    app.advance_clock(Duration::from_secs(12));
    let shown = screen(&mut app);
    let live: Vec<String> = shown.lines().map(|row| row.trim_end().to_owned()).collect();
    assert!(
        titled(
            &live,
            "── ◷ python3 scripts/forge_pr.py pr stat",
            "  4m 48s left"
        ),
        "{shown}"
    );
    let record = json!({
        "watcher": {
            "spec": { "probe": "python3 scripts/forge_pr.py pr status 2473", "everyMs": 10_000 },
            "lastOutput": "success  gate (test)", "probeCount": 2, "transientErrors": 0,
            "triggered": "succeeded", "triggerReason": "probe exited 0",
            "startedAt": 1_000_000, "limitMs": 3_600_000,
        },
        "createdAt": 1_000_000, "firedAt": 1_012_000, "waiting": false,
    });
    let text = "[met: probe exited 0 after 12s, 2 probes]\nsuccess  gate (test)";
    let rows = answered_as(&mut app, "wait", "w2", text, record, false);
    assert!(
        titled(
            &rows,
            "── ● python3 scripts/forge_pr.py pr status 2473 ─",
            "─ met · 12s · 2 probes"
        ),
        "{rows:#?}"
    );

    called_as(
        &mut app,
        "wait",
        "w3",
        json!({ "on": "exec://test -f done?every=30s", "for": "30m" }),
    );
    let details = json!({ "watch": "watch-1f", "probe": "test -f done", "everyMs": 30_000, "limitMs": 1_800_000, "detached": true });
    let text = "[watching every 30s for up to 30m: test -f done]\n[End the turn: you are woken when it is met or its limit passes.]";
    let rows = answered_as(&mut app, "wait", "w3", text, details, false);
    assert!(
        titled(
            &rows,
            "── ◷ test -f done ─",
            "─ watching · every 30s · limit 30m"
        ),
        "{rows:#?}"
    );
    assert!(
        rows.iter().all(|row| !row.contains("End the turn")),
        "{rows:#?}"
    );

    called_as(&mut app, "wait", "w4", json!({ "on": "clock://in 2m" }));
    let details =
        json!({ "wait": "wait-2a", "address": "clock://in 2m", "at": 1_120_000, "detached": true });
    let rows = answered_as(
        &mut app,
        "wait",
        "w4",
        "[waiting until 2026-12-01T15:42:00Z: clock://in 2m]",
        details,
        false,
    );
    assert!(
        titled(&rows, "── ◷ clock://in 2m ─", "─ waiting"),
        "{rows:#?}"
    );

    // A hold that ended before its time armed nothing: the card does not say it still waits.
    called_as(
        &mut app,
        "wait",
        "w5",
        json!({ "on": "clock://in 2m", "hold": 5 }),
    );
    let details = json!({ "waiting": true, "address": "clock://in 2m", "at": 1_120_000, "createdAt": 1_000_000, "firedAt": 1_003_000 });
    let text =
        "[not met yet: the hold ended before clock://in 2m came due at 2026-12-01T15:42:00Z]";
    let rows = answered_as(&mut app, "wait", "w5", text, details, false);
    assert!(
        titled(&rows, "── ◷ clock://in 2m ─", "─ not met"),
        "{rows:#?}"
    );

    app.reduce_agent(AgentEvent::MessageEnd {
        message: AgentMessage::Custom {
            custom_type: "heartbeat_prompt".to_owned(),
            content: UserContent::Text("<heartbeat job=\"wait-2a\">clock://in 2m came due at 2026-12-01T15:42:00Z: the wait you set has ended.</heartbeat>".to_owned()),
            display: true,
            details: Some(json!({ "jobId": "wait-2a", "rang": "clock://in 2m", "createdAt": 1_000_000, "firedAt": 1_120_000 })),
            timestamp: 0,
        },
    });
    let rows = flat_trimmed(&app.take_commits());
    assert!(
        titled(&rows, "── ● clock://in 2m ─", "─ came due · 2m 0s"),
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a job's script drawn as its output, or the wrong command named: a first line with
/// a tab is redrawn before it is compared, and a job number starts again in a new process.
#[test]
fn a_result_names_the_command_its_own_headline_names() -> TestResult {
    let mut app = running();
    let tabbed = "make\tall <<'EOF'\nstep one\nEOF";
    called(&mut app, "c1", json!({ "command": tabbed, "wait": 60 }));
    let details = json!({ "job": 1, "backgrounded": true, "timeoutSecs": 600, "afterMs": 60_000 });
    answered(
        &mut app,
        "c1",
        "[still running after 60s: now job 1, killed 600s after it started]",
        details,
        false,
    );
    called(&mut app, "c2", json!({ "job": 1 }));
    let text = format!("job 1 finished (exit 0): {tabbed}\nbuilt");
    let rows = answered(
        &mut app,
        "c2",
        &text,
        json!({ "job": 1, "exitCode": 0 }),
        false,
    );
    let title = rows.iter().position(|row| row.starts_with("── "));
    let body = rows.get(title.ok_or("no title")? + 1..).unwrap_or_default();
    assert!(body.iter().any(|row| row == "   built"), "{rows:#?}");
    assert!(
        body.iter().all(|row| !row.contains("step one")),
        "{rows:#?}"
    );

    // A later process numbers its first job 1 again; the old job 1's card is still in view.
    called(&mut app, "c3", json!({ "job": 1 }));
    let text = "job 1 finished (exit 0): cargo doc\ndocumented 16 crates";
    let rows = answered(
        &mut app,
        "c3",
        text,
        json!({ "job": 1, "exitCode": 0 }),
        false,
    );
    assert!(
        titled(&rows, "── ● cargo doc ─", "─ job 1 · exit 0"),
        "{rows:#?}"
    );
    assert!(
        rows.iter().any(|row| row == "   documented 16 crates"),
        "{rows:#?}"
    );

    // A command that prints the word is not a killed job.
    called(&mut app, "c4", json!({ "job": 1 }));
    let text = "job 1 finished (exit 0): echo ' killed (by hand)'\n killed (by hand)";
    let rows = answered(
        &mut app,
        "c4",
        text,
        json!({ "job": 1, "exitCode": 0 }),
        false,
    );
    assert!(
        titled(&rows, "── ● echo ' killed (by hand)' ─", "─ job 1 · exit 0"),
        "{rows:#?}"
    );
    let mut app = running();
    called(&mut app, "s1", json!({ "command": "make", "wait": 60 }));
    answered(
        &mut app,
        "s1",
        "backgrounded",
        json!({ "job": 1, "backgrounded": true }),
        false,
    );
    called(&mut app, "s2", json!({ "job": 1 }));
    let rows = answered(
        &mut app,
        "s2",
        "job 1 finished (exit 0): gmake\nbuilt",
        json!({ "job": 1, "exitCode": 0 }),
        false,
    );
    assert!(
        titled(&rows, "── ● gmake ─", "─ job 1 · exit 0"),
        "{rows:#?}"
    );
    Ok(())
}

/// A card is drawn at whatever width the pane has: one too narrow for its title keeps to it.
#[test]
fn a_wait_card_keeps_to_a_width_too_narrow_for_its_title() {
    use unicode_width::UnicodeWidthStr;
    let cell = Cell::Tool(ToolCell {
        name: "bash".to_owned(),
        call_id: "c1".to_owned(),
        status: ToolStatus::Done,
        summary: "$ just check".to_owned(),
        digest: None,
        preview: BECAME.lines().map(str::to_owned).collect(),
        elapsed_ms: 60_000,
        calls: 1,
        details: json!({ "command": "just check", "job": 26, "backgrounded": true, "timeoutSecs": 600, "afterMs": 900_000 }),
        pictures: Vec::new(),
    });
    let theme = Theme::new(ColorTier::TrueColor, true);
    // A command in double-width characters is cut by cells, not by characters.
    let Cell::Tool(mut wide) = cell.clone() else {
        return;
    };
    wide.details["command"] = json!("编译 全部 检查 构建 测试 发布");
    for width in [9, 24, 40] {
        let rows = common::flat(&Cell::Tool(wide.clone()).lines(
            width,
            &theme,
            TranscriptMode::Verbose,
            0,
        ));
        assert!(
            rows.iter().all(|row| row.width() <= width),
            "{width}: {rows:#?}"
        );
    }
    for width in [0, 1, 9, 24] {
        let rows = common::flat(&cell.lines(width, &theme, TranscriptMode::Verbose, 0));
        let marked = rows.iter().any(|row| row.contains('◷'));
        assert!(marked || width < 9, "{width}: {rows:#?}");
        assert!(
            rows.iter().all(|row| row.width() <= width.max(1)),
            "{width}: {rows:#?}"
        );
    }
}

/// Dies with the orb at rest while a `wait` has ended the turn: the prompt looks idle for a
/// session that is armed and wakes itself, and the owner typed "continue" into it.
#[test]
fn an_armed_wait_keeps_the_orb_live_until_the_next_turn() -> TestResult {
    let mut app = running();
    app.reduce_agent(AgentEvent::ToolExecutionEnd {
        tool_call_id: "w1".to_owned(),
        tool_name: "wait".to_owned(),
        result: yi_types::event::ToolResult {
            content: vec![],
            details: json!({"detached": true, "watch": "watch-1"}),
            usage: None,
            added_tool_names: None,
            terminate: Some(true),
        },
        is_error: false,
    });
    app.reduce_agent(AgentEvent::ToolExecutionEnd {
        tool_call_id: "b1".to_owned(),
        tool_name: "bash".to_owned(),
        result: yi_types::event::ToolResult {
            content: vec![],
            details: json!({}),
            usage: None,
            added_tool_names: None,
            terminate: None,
        },
        is_error: false,
    });
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(yi_types::event::RunEnd::Stop),
    });
    assert_eq!(
        app.orb_state(),
        Some(OrbState::Awaiting),
        "a call in the same batch ending after the wait disarmed the orb"
    );
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(yi_types::event::RunEnd::Stop),
    });
    assert_eq!(app.orb_state(), None, "the next turn's end is a real rest");
    Ok(())
}

/// Dies with the orb saying "Waiting…" after a wait that failed to arm: nothing will wake
/// the session, so the orb would promise a wake that never comes.
#[test]
fn a_wait_that_failed_to_arm_leaves_the_orb_at_rest() -> TestResult {
    let mut app = running();
    app.reduce_agent(AgentEvent::ToolExecutionEnd {
        tool_call_id: "w2".to_owned(),
        tool_name: "wait".to_owned(),
        result: yi_types::event::ToolResult {
            content: vec![],
            details: json!({}),
            usage: None,
            added_tool_names: None,
            terminate: None,
        },
        is_error: true,
    });
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(yi_types::event::RunEnd::Stop),
    });
    assert_eq!(app.orb_state(), None);
    Ok(())
}

fn armed() -> App {
    let mut app = running();
    app.set_kitty(true);
    app.reduce_agent(AgentEvent::ToolExecutionEnd {
        tool_call_id: "w3".to_owned(),
        tool_name: "wait".to_owned(),
        result: yi_types::event::ToolResult {
            content: vec![],
            details: json!({"detached": true, "watch": "watch-3"}),
            usage: None,
            added_tool_names: None,
            terminate: Some(true),
        },
        is_error: false,
    });
    app
}

fn ended(mut app: App) -> App {
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: Some(yi_types::event::RunEnd::Stop),
    });
    app
}

/// Dies with an armed orb over a session that moved on, a call after the wait or a fresh
/// session, or offering an Esc that has no turn to interrupt.
#[test]
fn an_armed_orb_offers_no_interrupt_and_rests_once_the_session_moves_on() -> TestResult {
    let mut app = ended(armed());
    let shown = screen(&mut app);
    assert!(
        shown.contains("Waiting…") && !shown.contains("interrupt"),
        "{shown}"
    );
    app.apply(yi_tui::port::Reply::Fresh {
        name: "fresh".to_owned(),
    });
    assert_eq!(app.orb_state(), None, "a fresh session kept the old wait");
    let mut app = armed();
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "b2".to_owned(),
        tool_name: "bash".to_owned(),
        args: json!({"command": "true"}),
    });
    assert_eq!(
        ended(app).orb_state(),
        None,
        "a call after the wait kept it armed"
    );
    Ok(())
}
