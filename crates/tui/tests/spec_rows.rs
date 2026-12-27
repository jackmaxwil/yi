//! A `spec` call in the transcript and over the composer: a table when it is made, then only
//! what each later check found, and one line that says where it stands.
use crate::common;

use std::error::Error;

use serde_json::{Value, json};
use yi_tui::app::App;
use yi_types::spec_row::SpecCall;

type TestResult = Result<(), Box<dyn Error>>;

const FOUND: &str = "Finished work named: the PRs, the combined build, the shared-feeds head, \
                     both decisions";

fn details(marks: [Option<&str>; 4], more: Value) -> Value {
    let asked = [
        (
            "The task in progress at the end",
            "Both threads at the cut named",
        ),
        ("What was finished before that", FOUND),
        ("What was still to do", "Outstanding work itemised"),
        (
            "Anything ambiguous about the stopping point, such as an edit that may have been \
             applied without being confirmed",
            "Unverified PR state, the unpushed head",
        ),
    ];
    let rows: Vec<Value> = (1..)
        .zip(asked.iter().zip(marks))
        .map(|(n, ((text, check), status))| {
            let mut row = json!({"id": format!("R{n}"), "text": text, "check": check});
            if let (Some(status), Some(row)) = (status, row.as_object_mut()) {
                row.insert("status".to_owned(), json!(status));
            }
            row
        })
        .collect();
    let mut call = json!({ "rows": rows });
    if let (Some(call), Value::Object(more)) = (call.as_object_mut(), more) {
        call.extend(more);
    }
    json!({ "spec": call })
}

fn ran(app: &mut App, id: &str, details: Value) -> Vec<String> {
    common::tool_ended(
        app,
        (id, "spec"),
        "spec: frozen, 4 requirements",
        false,
        details,
    );
    common::flat(&app.take_commits())
        .into_iter()
        .map(|row| row.trim_end().to_owned())
        .filter(|row| !row.is_empty())
        .collect()
}

fn app(width: usize) -> App {
    let mut app = common::app();
    app.set_width(width);
    app
}

fn pinned(details: &Value, width: usize) -> Vec<String> {
    let input = yi_tui::hud::HudInput {
        spec: SpecCall::read(details),
        width,
        ..yi_tui::hud::HudInput::default()
    };
    common::flat(&yi_tui::hud::render(&input, &theme()))
}

fn theme() -> yi_tui::colors::Theme {
    yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true)
}

/// What the composer's screen shows with no session behind it.
fn resting(app: &mut App) -> Result<Vec<String>, Box<dyn Error>> {
    let screen = common::screen(app, None, (100, 24))?;
    Ok(screen.0)
}

#[test]
fn a_made_spec_is_one_framed_table() {
    let rows = ran(
        &mut app(120),
        "s1",
        details([None; 4], json!({"listed": true})),
    );
    assert_eq!(
        rows.first().map(String::as_str),
        Some("  Spec  0/4"),
        "{rows:#?}"
    );
    let framed = rows.get(1..).unwrap_or_default();
    let edges = framed.iter().filter(|row| row.contains('├')).count();
    assert_eq!(edges, 1, "only the header is ruled off: {rows:#?}");
    let header = framed.get(1).map(String::as_str).unwrap_or_default();
    assert!(
        header.contains("Request") && header.contains("Check"),
        "{rows:#?}"
    );
    for id in ["R1", "R2", "R3", "R4"] {
        assert!(
            framed
                .iter()
                .any(|row| row.contains('○') && row.contains(id)),
            "no row for {id}: {rows:#?}"
        );
    }
    assert!(
        !rows.iter().any(|row| row.contains("spec: frozen")),
        "{rows:#?}"
    );
}

#[test]
fn a_later_check_prints_only_what_it_found() {
    let marks = [Some("green"), Some("red"), Some("green"), Some("green")];
    let mut wide = app(120);
    let rows = ran(&mut wide, "s2", details(marks, json!({})));
    assert_eq!(
        rows,
        [
            "  Spec  3/4",
            "  ✓ R1 R3 R4",
            "  ✕ R2  What was finished before that     Finished work named: the PRs, the combined build, the shared-feeds head,",
            "                                          both decisions",
        ]
    );
    let narrow = ran(&mut app(50), "s3", details(marks, json!({})));
    assert!(
        narrow.iter().all(|row| row.chars().count() <= 50),
        "{narrow:#?}"
    );
    let words = narrow.join(" ");
    let words: Vec<&str> = words.split_whitespace().collect();
    assert!(
        words.join(" ").ends_with(FOUND),
        "the check is cut: {narrow:#?}"
    );
}

#[test]
fn a_later_check_keeps_each_metrics_number_and_the_note() {
    let rows = [
        json!({"id": "R1", "text": "out.txt exists", "status": "green"}),
        json!({"id": "R2", "text": "size", "check": "bytes 4096", "metric": true}),
    ];
    let note = "2 lines of the check name no request";
    let found = json!({"spec": {"rows": rows, "note": note}});
    let printed = ran(&mut app(100), "s6", found.clone());
    assert_eq!(
        printed,
        [
            "  Spec  1/1",
            "  ✓ R1",
            "  · R2  size                              bytes 4096",
            "    2 lines of the check name no request",
        ]
    );
    let failing = details([Some("red"); 4], json!({}));
    let resting = pinned(&failing, 40);
    assert_eq!(resting.len(), 1, "one line rests: {resting:#?}");
    assert!(
        resting.first().is_some_and(|row| row.ends_with('…')),
        "{resting:#?}"
    );
}

#[test]
fn the_resting_beads_are_the_rows_the_count_counts() {
    let rows = [
        json!({"id": "R1", "text": "out.txt exists", "status": "red"}),
        json!({"id": "R2", "text": "size", "metric": true}),
    ];
    let line = pinned(&json!({"spec": {"rows": rows}}), 100);
    assert_eq!(line, [" Spec  0/1  ●  ✕ out.txt exists"]);
}

#[test]
fn a_refused_spec_says_why_and_leaves_the_pinned_one_alone() {
    let mut app = app(100);
    let why = json!({"spec": {"trouble": ["report.md is outside the project folder"]}});
    common::tool_ended(&mut app, ("s4", "spec"), "freeze refused:", true, why);
    let rows = common::flat_trimmed(&app.take_commits());
    let rows: Vec<&String> = rows.iter().filter(|row| !row.is_empty()).collect();
    assert_eq!(
        rows,
        ["  Spec", "  ✕ report.md is outside the project folder"]
    );
}

#[test]
fn the_resting_line_names_the_row_to_look_at_and_goes_once_all_pass() {
    let green = Some("green");
    let red = details([green, Some("red"), green, green], json!({}));
    assert_eq!(
        pinned(&red, 100),
        [" Spec  3/4  ●●●●  ✕ What was finished before that"]
    );
    assert_eq!(
        pinned(&details([None; 4], json!({})), 100),
        [" Spec  0/4  ○○○○  ○ The task in progress at the end"]
    );
    let whole = details([green; 4], json!({}));
    assert!(
        pinned(&whole, 100).is_empty(),
        "a passed spec needs no line"
    );
    let stale = details([green; 4], json!({"stale": true}));
    assert_eq!(pinned(&stale, 100), [" Spec  4/4  ●●●●  ↻ Stale"]);
}

#[test]
fn a_write_after_the_check_makes_the_pinned_spec_stale() -> TestResult {
    let mut app = app(100);
    ran(&mut app, "s5", details([Some("green"); 4], json!({})));
    assert!(!resting(&mut app)?.iter().any(|row| row.contains("Spec")));
    common::tool_ended(&mut app, ("w1", "write"), "wrote", false, json!({}));
    let rows = resting(&mut app)?;
    let line = rows.iter().find(|row| row.contains("Spec"));
    let line = line.ok_or_else(|| format!("no spec line: {rows:#?}"))?;
    assert!(line.contains("4/4  ●●●●  ↻ Stale"), "{line:?}");
    Ok(())
}
