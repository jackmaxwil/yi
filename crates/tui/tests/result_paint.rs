use std::error::Error;

use ratatui::style::{Color, Modifier, Style};
use serde_json::{Value, json};
use yi_tui::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::highlight::Token;
use yi_tui::result_paint::{sniff, text_spans};
use yi_tui::transcript::show_controls;

type TestResult = Result<(), Box<dyn Error>>;
type Spans = Vec<(String, Style)>;

fn theme() -> Theme {
    Theme {
        tool_color: true,
        ..Theme::new(ColorTier::TrueColor, true)
    }
}

fn card(name: &str, argument: &str, preview: &[&str], status: ToolStatus, details: Value) -> Spans {
    card_in(&theme(), name, argument, preview, (status, details))
}

/// The theme the app starts with: `theme.toolColor` unset, so tool cards are grey.
fn grey() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn card_in(
    theme: &Theme,
    name: &str,
    argument: &str,
    preview: &[&str],
    (status, details): (ToolStatus, Value),
) -> Spans {
    let cell = ToolCell {
        name: name.to_owned(),
        call_id: String::new(),
        status,
        summary: ToolCell::summary_of(name, argument),
        digest: None,
        preview: preview.iter().map(|row| show_controls(row)).collect(),
        elapsed_ms: 0,
        calls: 1,
        details,
    };
    Cell::Tool(cell)
        .lines(100, theme, TranscriptMode::Verbose, 0)
        .iter()
        .flat_map(|line| line.spans.clone())
        .map(|span| (span.content.into_owned(), span.style))
        .collect()
}

fn done(name: &str, argument: &str, preview: &[&str]) -> Spans {
    card(name, argument, preview, ToolStatus::Done, json!({}))
}

fn printed(stdout: &str) -> Spans {
    let details = json!({ "code": "x", "stdout": stdout });
    card("ipython", "x", &[], ToolStatus::Done, details)
}

fn carries(spans: &[(String, Style)], text: &str, token: Token) -> bool {
    let want = theme().syntax_style(token);
    spans
        .iter()
        .any(|(content, style)| content.trim() == text && style.fg == want.fg)
}

fn pathed(spans: &[(String, Style)], text: &str) -> bool {
    let want = theme().cyan;
    spans
        .iter()
        .any(|(content, style)| content == text && style.fg == Some(want))
}

fn shows_escape(spans: &[(String, Style)]) -> bool {
    spans.iter().any(|(t, _)| t.contains(['␛', '\x1b']))
}

#[test]
fn painter_marks_a_path_and_its_line_in_prose() {
    let spans: Spans = text_spans(
        "  --> crates/tui/src/cell.rs:551:9 failed.",
        &theme(),
        Style::default(),
    )
    .into_iter()
    .map(|span| (span.content.into_owned(), span.style))
    .collect();
    assert!(pathed(&spans, "crates/tui/src/cell.rs:551:9"), "{spans:?}");
}

/// Dies with a search hit's location left plain when its line has no indent: `grep -n` puts
/// no space after `path:line:`, so three hits in a row read coloured, plain, coloured.
#[test]
fn a_hits_location_is_marked_whether_or_not_its_line_is_indented() {
    let rows = [
        "crates/acp/src/daemon.rs:527:            \"_yi/settings\" | \"_yi/set_default\" => self.settings(client, id, &method, &frame),",
        "crates/acp/src/lib.rs:35:use yi_runtime::{AgentSession, Asker, Shower, SubagentHost, pickable_models, select_model};",
        "crates/acp/src/lib.rs:175:    let mut offered = pickable_models(model);",
        "crates/console/src/app/settings.rs:93:17:\"_yi/settings\",",
    ];
    let command = "grep -n \"_yi/settings\\|pickable\" crates/acp/src/*.rs";
    let done = (ToolStatus::Done, json!({}));
    let spans = card_in(&grey(), "bash", command, &rows, done);
    let hue = Some(grey().cyan);
    let marked: Vec<&str> = spans
        .iter()
        .filter(|(_, style)| style.fg == hue)
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(
        marked,
        [
            "crates/acp/src/daemon.rs:527",
            "crates/acp/src/lib.rs:35",
            "crates/acp/src/lib.rs:175",
            "crates/console/src/app/settings.rs:93:17",
        ],
        "{spans:?}"
    );

    // A word with colons and numbers in it that names no file stays as it was.
    for row in [
        "12:30:45:left",
        "v1.2:3:x",
        "ratio:3:4",
        "key:35:value",
        "lib.rs::35:x",
    ] {
        let spans = text_spans(row, &grey(), Style::default());
        assert!(
            spans.iter().all(|span| span.style.fg != hue),
            "{row}: {spans:?}"
        );
    }
}

#[test]
fn painter_leaves_versions_and_slashed_words_unmarked() {
    let row = "see https://example.com/search?q=docs/guide.rs&n=2, api.example.com:443, v1.2.3, and/or 3/4 or e.g. this";
    let spans = text_spans(row, &theme(), Style::default());
    let want = theme().cyan;
    assert!(
        !spans.iter().any(|span| span.style.fg == Some(want)),
        "{spans:?}"
    );
    assert!(
        spans.iter().any(
            |span| span.content.starts_with("https://") && span.style.fg == Some(theme().blue5)
        ),
        "{spans:?}"
    );
}

#[test]
fn painter_types_untyped_output_by_its_content() {
    let rows = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    assert!(sniff(&rows("{\"a\": 1}")).is_some());
    assert!(sniff(&rows("diff --git a/x b/x\n@@ -1 +1 @@")).is_some());
    assert!(sniff(&rows("#!/usr/bin/env python3\nprint(1)")).is_some());
    assert!(sniff(&rows("[1/3] Compiling yi-tui")).is_none());
    assert!(sniff(&rows("--- time crates\ncrates/x.rs:1:fn f() {}")).is_none());
    assert!(sniff(&rows("total 8\ndrwxr-xr-x  2 me  staff")).is_none());
    assert!(sniff(&rows("[[package]]\nname = \"yi\"")).is_none());
}

#[test]
fn malformed_back_to_back_escapes_and_junk_params_keep_the_colour() {
    let spans = printed("\u{1b}\u{1b}[31mred\u{1b}[0m \u{1b}(Bplain \u{1b}[31;999mstill\n");
    assert!(!shows_escape(&spans), "{spans:?}");
    let red = |text: &str| {
        spans
            .iter()
            .any(|(content, style)| content == text && style.fg == Some(Color::Indexed(1)))
    };
    assert!(red("red"), "{spans:?}");
    assert!(red("still"), "{spans:?}");
    assert!(
        !spans.iter().any(|(content, _)| content.contains("[31m")),
        "{spans:?}"
    );
}

#[test]
fn search_notice_rows_are_not_parsed_as_the_file() {
    let spans = done(
        "grep",
        "fn",
        &[
            "[src/lib.rs#AB12]",
            "1:fn main() {}",
            "[cap reached: 1 of 9 hits; let the next page run]",
        ],
    );
    assert!(!carries(&spans, "let", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "fn", Token::Keyword), "{spans:?}");
}

#[test]
fn read_from_the_middle_of_a_file_is_coloured() {
    let spans = done(
        "read",
        "src/lib.rs",
        &["40:    let total = palette.count();"],
    );
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
}

#[test]
fn read_with_no_extension_is_typed_by_its_shebang() {
    let spans = done(
        "read",
        "scripts/run",
        &["1:#!/usr/bin/env python3", "2:import sys"],
    );
    assert!(carries(&spans, "import", Token::Keyword), "{spans:?}");
}

#[test]
fn read_streaming_write_is_coloured_by_its_path() {
    let spans = card(
        "write",
        "src/main.rs",
        &["fn main() {"],
        ToolStatus::Running,
        Value::Null,
    );
    assert!(carries(&spans, "fn", Token::Keyword), "{spans:?}");
}

#[test]
fn read_finished_write_report_is_not_parsed_as_its_file() {
    let spans = done("write", "src/main.rs", &["Wrote 12 bytes to src/main.rs"]);
    assert!(!carries(&spans, "12", Token::Number), "{spans:?}");
}

#[test]
fn search_hits_and_context_are_coloured_under_their_file() {
    let spans = done(
        "grep",
        "fn ",
        &[
            "[src/paint.rs#AB12]",
            "19-impl Palette {",
            "20:    pub fn new() -> Self {",
            "--",
            "44:    fn fmt(&self)",
        ],
    );
    assert!(pathed(&spans, "src/paint.rs"), "{spans:?}");
    assert!(carries(&spans, "impl", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "pub", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "fn", Token::Keyword), "{spans:?}");
    assert!(
        !spans.iter().any(|(content, _)| content.contains("AB12")),
        "{spans:?}"
    );
}

#[test]
fn search_context_rows_keep_the_separator_that_marks_the_hit() {
    let spans = done(
        "grep",
        "fn ",
        &[
            "[src/paint.rs#AB12]",
            "19-impl Palette {",
            "20:    pub fn new() -> Self {",
        ],
    );
    assert!(spans.iter().any(|(t, _)| t == "  19-"), "{spans:?}");
    assert!(
        spans.iter().any(|(content, _)| content == "  20 "),
        "{spans:?}"
    );
    assert_eq!("  19-".chars().count(), "  20 ".chars().count());
}

#[test]
fn search_hit_with_a_dash_digit_dash_in_its_text_is_a_hit() {
    let spans = done("grep", "a-1-b", &["12:let x = a-1-b;"]);
    assert!(
        spans.iter().any(|(content, _)| content == "  12 "),
        "{spans:?}"
    );
    assert!(
        !spans
            .iter()
            .any(|(content, _)| content.contains("12:let x = a")),
        "{spans:?}"
    );
}

#[test]
fn search_hit_with_a_colon_digit_colon_in_its_text_is_a_hit() {
    let spans = done("grep", "x", &["12:at 10:30:00"]);
    assert!(
        spans.iter().any(|(content, _)| content == "  12 "),
        "{spans:?}"
    );
    assert!(
        !spans
            .iter()
            .any(|(content, _)| content.contains("12:at 10")),
        "{spans:?}"
    );
}

#[test]
fn search_rows_past_the_tag_cap_are_coloured_with_their_context() {
    let spans = done(
        "grep",
        "fn ",
        &[
            "src/paint.rs-19-impl Palette {",
            "src/paint.rs:20:    pub fn new() -> Self {",
        ],
    );
    assert!(pathed(&spans, "src/paint.rs"), "{spans:?}");
    assert!(carries(&spans, "impl", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "pub", Token::Keyword), "{spans:?}");
    assert!(
        spans.iter().any(|(content, _)| content == "  19-"),
        "{spans:?}"
    );
}

#[test]
fn notebook_colour_codes_render_as_colour() {
    let spans = printed(
        "\u{1b}[1;31merror\u{1b}[0m: unused variable \u{1b}[1m`total`\u{1b}[0m\n  \u{1b}[34m-->\u{1b}[0m \
         src/main.rs:55:9\n\u{1b}]8;;https://x\u{7}link\u{1b}]8;;\u{7} \u{1b}[38;2;1;2;3mrgb\u{1b}[K\n",
    );
    assert!(!shows_escape(&spans), "{spans:?}");
    let error = spans.iter().find(|(content, _)| content == "error");
    assert!(
        error.is_some_and(|(_, style)| style.fg == Some(Color::Indexed(1))
            && style.add_modifier.contains(Modifier::BOLD)),
        "{spans:?}"
    );
    assert!(pathed(&spans, "src/main.rs:55:9"), "{spans:?}");
    assert!(
        spans
            .iter()
            .any(|(content, style)| content == "rgb" && style.fg == Some(Color::Rgb(1, 2, 3))),
        "{spans:?}"
    );
}

#[test]
fn grey_cards_keep_call_text_bright() {
    let rows = [
        "--- kimi",
        "163:let x = 4;",
        "\u{1b}[31mE\u{1b}[0m a/b.rs:5",
        &"x".repeat(2400),
    ];
    let done = (ToolStatus::Done, json!({}));
    let spans = card_in(&grey(), "bash", "ls -la && echo 'hi'", &rows, done.clone());
    let (dim, tone) = (Some(theme().dim), grey().tool_text().fg);
    let has = |row: &str, fg| spans.iter().any(|(t, s)| t.contains(row) && s.fg == fg);
    assert!(rows.into_iter().take(2).all(|r| has(r, tone)), "{spans:?}");
    assert!(
        has("E ", tone) && pathed(&spans, "a/b.rs:5") && has("… 24 of 26 rows", dim),
        "{spans:?}"
    );
    assert!(carries(&spans, "'hi'", Token::Str), "{spans:?}");
    let read = card_in(&grey(), "read", "src/lib.rs", &["40:    let n = 1;"], done);
    assert!(!carries(&read, "let", Token::Keyword), "{read:?}");
    assert!(
        read.iter()
            .any(|(t, s)| t.contains("let n") && s.fg == tone),
        "{read:?}"
    );
    let ran = json!({ "code": "import os", "stdout": "\u{1b}[31mred\u{1b}[0m a/b.rs:5\n" });
    let cell = card_in(&grey(), "ipython", "x", &[], (ToolStatus::Done, ran));
    assert!(
        cell.iter().any(|(t, s)| t.trim() == "red" && s.fg == tone) && pathed(&cell, "a/b.rs:5"),
        "{cell:?}"
    );
}

/// The command is the owner's own, a chain with a `sed` script and two redirects.
#[test]
fn a_grey_card_still_colours_the_code_it_ran() {
    let command = "cd ~/.yi/lanes/897d6e9162485667/24 && grep -E \"^FAIL\" -A2 /tmp/infer/fix-g4.log | grep -E \"write|says\" | head; sed -i '' -e 's/tests +23/tests +20/' docs/changes/2026-11-30-console-notice-beside-dropped.md && bash scripts/guardrails/check_guardrails.sh --fast > /tmp/infer/fix-g5.log 2>&1";
    let done = (ToolStatus::Done, json!({}));
    let spans = card_in(&grey(), "bash", command, &["FAIL request_budget"], done);
    assert!(carries(&spans, "\"^FAIL\"", Token::Str), "{spans:?}");
    assert!(
        carries(&spans, "'s/tests +23/tests +20/'", Token::Str),
        "{spans:?}"
    );
    let tone = grey().tool_text().fg;
    assert!(
        spans
            .iter()
            .any(|(t, s)| t.contains("request_budget") && s.fg == tone),
        "{spans:?}"
    );
    let ran = json!({ "code": "import os", "stdout": "ok\n" });
    let cell = card_in(&grey(), "ipython", "x", &[], (ToolStatus::Done, ran));
    assert!(carries(&cell, "import", Token::Keyword), "{cell:?}");
}

#[test]
fn coloured_shell_rows_are_typed_by_content_and_keep_the_programs_colour() {
    let spans = done("bash", "curl", &["{\"count\": 3}"]);
    assert!(carries(&spans, "3", Token::Number), "{spans:?}");
    let rows = [
        "--- kimi",
        "163:let x = 4;",
        "\u{1b}[31mE\u{1b}[0m a/b.rs:5",
    ];
    let spans = done("bash", "x", &rows);
    let bright = |row: &str| {
        spans
            .iter()
            .any(|(t, s)| t == row && s.fg == Some(theme().text))
    };
    assert!(bright("--- kimi") && bright("163:let x = 4;"), "{spans:?}");
    let red = |(t, s): &(String, Style)| t == "E" && s.fg == Some(Color::Indexed(1));
    assert!(
        spans.iter().any(red) && pathed(&spans, "a/b.rs:5"),
        "{spans:?}"
    );
}

#[test]
fn shell_digest_drops_colour_codes() {
    let digest = ToolCell::digest_of("bash", "\u{1b}[32mok\u{1b}[0m 3 passed", &json!({}), false);
    assert_eq!(digest.as_deref(), Some("ok 3 passed"));
}

#[test]
fn malformed_escapes_cut_or_stray_are_dropped() {
    let spans = done(
        "bash",
        "x",
        &["ok \u{1b}", "half \u{1b}[1;3", "bell \u{7} kept"],
    );
    assert!(!shows_escape(&spans), "{spans:?}");
    assert!(
        spans.iter().any(|(content, _)| content == "ok"),
        "{spans:?}"
    );
    assert!(
        spans
            .iter()
            .any(|(content, _)| content.contains('\u{2407}')),
        "{spans:?}"
    );
}

#[test]
fn malformed_non_ascii_path_is_marked_without_a_panic() {
    let spans = printed("voir café/ñandú.rs:3 ✓ — fini\n");
    assert!(pathed(&spans, "café/ñandú.rs:3"), "{spans:?}");
}

#[test]
fn malformed_parse_error_restarts_on_the_next_row() -> TestResult {
    let wide = format!("1:let s = \"{}\u{2026}", "a".repeat(5_000));
    let spans = done("read", "src/lib.rs", &[&wide, "2:let total = 1;"]);
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
    Ok(())
}

#[test]
fn notebook_output_colours_codes_and_json() {
    let details = json!({
        "code": "print(r)",
        "stdout": "\u{1b}[31mFAILED\u{1b}[0m tests/test_a.py:12\n",
        "result": "{\"rows\": 4, \"name\": \"thr",
    });
    let spans = card("ipython", "print(r)", &[], ToolStatus::Done, details);
    assert!(!shows_escape(&spans), "{spans:?}");
    assert!(
        spans
            .iter()
            .any(|(content, style)| content == "FAILED" && style.fg == Some(Color::Indexed(1))),
        "{spans:?}"
    );
    assert!(pathed(&spans, "tests/test_a.py:12"), "{spans:?}");
    assert!(carries(&spans, "4", Token::Number), "{spans:?}");
}

/// A poll loop from the owner's session: a keyword, a variable, a flag, a pipe and a string.
const POLL: &str = "for i in $(seq 1 55); do st=$(~/go/bin/fgj api --hostname git.example.invalid \"repos/apex/yi/commits/$S/status\" 2>/dev/null | python3 -c 'import json,sys'); case \"$st\" in \"0 \"[1-9]*) break;; esac; sleep 10; done";

#[test]
fn a_shell_line_bolds_its_commands_and_colours_each_kind_apart() {
    let spans = card_in(&grey(), "bash", POLL, &[], (ToolStatus::Done, json!({})));
    let of = |text: &str| {
        spans
            .iter()
            .find(|(t, _)| t.trim() == text)
            .map(|(_, s)| *s)
    };
    let bold = |text| of(text).is_some_and(|s| s.add_modifier.contains(Modifier::BOLD));
    assert!(bold("sleep") && !bold("|") && !bold("for"), "{spans:?}");
    let string = spans.iter().find(|(t, _)| t.contains("import json"));
    let kinds = ["sleep", "--hostname", "st", "|"].map(|text| of(text).and_then(|s| s.fg));
    let kinds = [kinds.as_slice(), &[string.and_then(|(_, s)| s.fg)]].concat();
    let apart = (0..kinds.len()).all(|i| kinds[i].is_some() && !kinds[..i].contains(&kinds[i]));
    assert!(apart && bold("~/go/bin/fgj"), "{kinds:?} {spans:?}");
}

/// Rows this session's gate printed: a passing summary that says "0 failed", verdicts, a path.
const GATE: [&str; 6] = [
    "test result: ok. 170 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.60s",
    "FAIL crate_size (console 23886/23889, tui 25755/25750)",
    "ok   commit_style (3 commits)",
    "warning: unused variable: `count`",
    "error[E0425]: cannot find value `flash` in this scope",
    "  --> crates/console/src/render.rs:781:22",
];

#[test]
fn a_grey_result_is_readable_and_marks_what_a_reader_acts_on() -> TestResult {
    let (theme, done) = (grey(), (ToolStatus::Done, json!({})));
    let spans = card_in(&theme, "bash", "just check", &GATE, done.clone());
    let fg = |text: &str| {
        spans
            .iter()
            .find(|(t, _)| t.trim() == text)
            .and_then(|(_, s)| s.fg)
    };
    let marks = [fg("FAIL"), fg("error"), fg("warning"), fg("ok")];
    let want = [theme.error, theme.error, theme.warning, theme.success].map(Some);
    assert_eq!(marks, want, "{spans:?}");
    let summary = spans
        .iter()
        .find(|(t, _)| t.contains("ok. 170 passed; 0 failed"));
    let Some(Color::Rgb(r, g, b)) = summary.and_then(|(_, s)| s.fg) else {
        return Err(format!("the passing summary is split or uncoloured: {spans:?}").into());
    };
    let clear = yi_tui::colors::contrast(Color::Rgb(r, g, b), Color::Rgb(0x22, 0x24, 0x36))
        .ok_or("RGB contrast unavailable")?;
    assert!(clear >= 7.0, "a result row is {clear:.1}:1 on the ground");
    assert!(
        pathed(&spans, "crates/console/src/render.rs:781:22"),
        "{spans:?}"
    );
    assert!(spans.iter().all(|(_, s)| s.bg.is_none()), "{spans:?}");
    let read = card_in(&theme, "read", "src/lib.rs", &["40:error: String,"], done);
    let code = read.iter().find(|(t, _)| t.contains("error: String,"));
    assert_eq!(
        code.and_then(|(_, s)| s.fg),
        Some(Color::Rgb(r, g, b)),
        "{read:?}"
    );
    assert!(
        read.iter()
            .any(|(t, s)| t.trim() == "40" && s.fg == Some(theme.dim)),
        "{read:?}"
    );
    Ok(())
}

/// Dies with everything inside `S=$(…)` in the string colour and `~/go/bin/fgj` in two colours.
#[test]
fn a_substitution_is_code_and_a_home_path_command_is_one_word() {
    let done = (ToolStatus::Done, json!({}));
    let spans = card_in(
        &grey(),
        "bash",
        "S=$(git rev-parse HEAD); ~/go/bin/fgj api",
        &[],
        done,
    );
    let inside = spans.iter().find(|(t, _)| t.contains("rev-parse HEAD"));
    assert_eq!(
        inside.and_then(|(_, s)| s.fg),
        Some(grey().text),
        "{spans:?}"
    );
    assert!(carries(&spans, "~/go/bin/fgj", Token::Command), "{spans:?}");
}
