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
    Theme::new(ColorTier::TrueColor, true)
}

fn card(name: &str, argument: &str, preview: &[&str], status: ToolStatus, details: Value) -> Spans {
    card_in(&theme(), name, argument, preview, (status, details))
}

/// `theme.toolColor` off: tool cards are grey, call and result.
fn grey() -> Theme {
    Theme {
        call_color: false,
        result_color: false,
        ..Theme::new(ColorTier::TrueColor, true)
    }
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
    let hue = Some(theme().cyan);
    let spans: Vec<_> = rows
        .iter()
        .flat_map(|row| text_spans(row, &theme(), Style::default()))
        .collect();
    let marked: Vec<&str> = spans
        .iter()
        .filter(|span| span.style.fg == hue)
        .map(|span| span.content.as_ref())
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
        let spans = text_spans(row, &theme(), Style::default());
        assert!(
            spans.iter().all(|span| span.style.fg != hue),
            "{row}: {spans:?}"
        );
    }
}

/// Dies with the code a shell command printed left in one colour: `sed -n 22,57p settings.rs`
/// showed forty rows of Rust as plain text, in the grey card and in the coloured one.
#[test]
fn a_shell_result_colours_the_code_its_command_printed() {
    let rows = [
        "pub fn tab_name(tab: usize) -> &'static str {",
        "    match tab {",
        "        SESSION => \"Session\",",
        "        n => TABS.get(n.saturating_sub(1)).copied().unwrap_or(\"?\"),",
        "    }",
        "}",
    ];
    let command = "sed -n 22,57p crates/console/src/settings.rs; sed -n 761,935p crates/console/src/settings.rs";
    let spans = done("bash", command, &rows);
    assert!(carries(&spans, "match", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "\"Session\"", Token::Str), "{spans:?}");

    let grey = card_in(
        &grey(),
        "bash",
        command,
        &rows,
        (ToolStatus::Done, json!({})),
    );
    let keyword = theme().syntax_style(Token::Keyword).fg;
    assert!(
        !grey
            .iter()
            .any(|(text, style)| text.trim() == "match" && style.fg == keyword),
        "{grey:?}"
    );

    // A program that was run, not printed, says nothing about what its output is written in.
    for command in [
        "python3 scripts/tab.py",
        "cargo test -p yi-tui",
        "wc -l src/tab.rs",
    ] {
        let spans = done("bash", command, &rows);
        assert!(
            !carries(&spans, "match", Token::Keyword),
            "{command}: {spans:?}"
        );
    }
}

#[test]
fn grep_pattern_is_not_a_printed_file() {
    for program in ["grep", "egrep", "fgrep", "rg"] {
        for args in [
            "-n \"README.md\"",
            "-n \"see README.md\"",
            "-n 'see the README.md here'",
            "--regexp=README.md",
            "-eREADME.md",
        ] {
            let command = format!("{program} {args} src/lib.rs");
            let spans = done("bash", &command, &["35:use std::io;"]);
            assert!(
                carries(&spans, "use", Token::Keyword),
                "{command}: {spans:?}"
            );
        }
    }
}

/// Dies with search hits in a shell result left plain: a hit names its own file, so each row
/// is coloured by that file's language whatever else the command printed.
#[test]
fn a_shell_results_search_hits_are_coloured_by_their_own_files() {
    let rows = [
        "15:yi-tui = { workspace = true }",
        "15:\"yi-console\" = [\"yi-types\", \"yi-tui\", \"yi-browser\"]",
        "crates/acp/src/daemon.rs:527:            \"_yi/settings\" | \"_yi/set_default\" => self.settings(client, id, &method, &frame),",
        "crates/acp/src/lib.rs:35:use yi_runtime::{AgentSession, Asker, Shower, SubagentHost, pickable_models, select_model};",
        "crates/acp/src/lib.rs:175:    let mut offered = pickable_models(model);",
        "crates/console/src/app/settings.rs:93:17:\"_yi/settings\",",
        "crates/console/src/app/settings.rs-94-    let cursor = 3;",
        "fn commit(settings: &Settings, options: &[acp::SessionConfigOption], value: Value) -> Intent {",
        "    if settings.tab == SESSION {",
    ];
    let command = "grep -n \"yi-runtime\\|yi-tui\" crates/console/Cargo.toml; grep -n \"_yi/settings\\|pickable\" crates/acp/src/*.rs crates/console/src/app/*.rs | head -20; sed -n 457,500p crates/console/src/settings.rs";
    let spans = done("bash", command, &rows);
    for location in [
        "crates/acp/src/daemon.rs:527",
        "crates/acp/src/lib.rs:35",
        "crates/acp/src/lib.rs:175",
        "crates/console/src/app/settings.rs:93:17",
        "crates/console/src/app/settings.rs-94",
    ] {
        assert!(pathed(&spans, location), "{location}: {spans:?}");
    }
    for (word, token) in [
        ("use", Token::Keyword),
        ("let", Token::Keyword),
        ("\"_yi/set_default\"", Token::Str),
        ("\"yi-console\"", Token::Str),
        ("3", Token::Number),
        ("fn", Token::Keyword),
        ("if", Token::Keyword),
    ] {
        assert!(carries(&spans, word, token), "{word}: {spans:?}");
    }
    let dim = theme().dim_style().fg;
    assert!(
        spans
            .iter()
            .any(|(text, style)| text == "15:" && style.fg == dim),
        "{spans:?}"
    );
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
        has("E a/b.rs:5", tone) && has("… 24 of 26 rows", dim),
        "{spans:?}"
    );
    assert!(
        spans.iter().any(|(t, _)| t == "ls -la && echo 'hi'"),
        "{spans:?}"
    );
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
        cell.iter()
            .any(|(t, s)| t.trim() == "red a/b.rs:5" && s.fg == tone),
        "{cell:?}"
    );
}

/// Dies with one switch deciding both: the owner asked for "two settings: one for results, one
/// for call", so each side of a card is coloured or grey whatever the other is.
#[test]
fn the_call_and_the_result_are_coloured_apart() {
    let rows = [
        "pub fn tab_name(tab: usize) -> &'static str {",
        "    match tab {",
    ];
    let command = "sed -n 22,57p \"crates/console/src/settings.rs\"";
    let done = (ToolStatus::Done, json!({}));
    let ran = json!({ "code": "import os", "stdout": "{\"a\": 1}\n" });
    let tone = grey().tool_text().fg;
    let call_only = Theme {
        result_color: false,
        ..theme()
    };
    let spans = card_in(&call_only, "bash", command, &rows, done.clone());
    assert!(carries(&spans, "sed", Token::Command), "{spans:?}");
    assert!(
        spans
            .iter()
            .any(|(t, s)| t == "    match tab {" && s.fg == tone),
        "{spans:?}"
    );
    let cell = card_in(
        &call_only,
        "ipython",
        "x",
        &[],
        (ToolStatus::Done, ran.clone()),
    );
    assert!(carries(&cell, "import", Token::Keyword), "{cell:?}");
    assert!(!carries(&cell, "1", Token::Number), "{cell:?}");

    let result_only = Theme {
        call_color: false,
        ..theme()
    };
    let spans = card_in(&result_only, "bash", command, &rows, done);
    assert!(spans.iter().any(|(t, _)| t == command), "{spans:?}");
    assert!(carries(&spans, "match", Token::Keyword), "{spans:?}");
    let cell = card_in(&result_only, "ipython", "x", &[], (ToolStatus::Done, ran));
    assert!(!carries(&cell, "import", Token::Keyword), "{cell:?}");
    assert!(carries(&cell, "1", Token::Number), "{cell:?}");
}

/// The command is the owner's own, a chain with a `sed` script and two redirects.
#[test]
fn a_grey_card_colours_nothing_it_ran_and_a_coloured_one_all_of_it() {
    let command = "cd ~/.yi/lanes/897d6e9162485667/24 && grep -E \"^FAIL\" -A2 /tmp/infer/fix-g4.log | grep -E \"write|says\" | head; sed -i '' -e 's/tests +23/tests +20/' docs/changes/2026-11-30-console-notice-beside-dropped.md && bash scripts/guardrails/check_guardrails.sh --fast > /tmp/infer/fix-g5.log 2>&1";
    let done = (ToolStatus::Done, json!({}));
    let rows = ["FAIL request_budget"];
    let spans = card_in(&grey(), "bash", command, &rows, done.clone());
    let hues = [
        theme().syntax_style(Token::Str).fg,
        theme().syntax_style(Token::Command).fg,
        Some(theme().error),
        Some(theme().cyan),
    ];
    assert!(
        spans.iter().all(|(_, s)| !hues.contains(&s.fg)),
        "{spans:?}"
    );
    let tone = grey().tool_text().fg;
    assert!(
        spans
            .iter()
            .any(|(t, s)| t == "FAIL request_budget" && s.fg == tone),
        "{spans:?}"
    );
    let ran = json!({ "code": "import os", "stdout": "ok\n" });
    let cell = card_in(
        &grey(),
        "ipython",
        "x",
        &[],
        (ToolStatus::Done, ran.clone()),
    );
    assert!(!carries(&cell, "import", Token::Keyword), "{cell:?}");
    let raised =
        json!({ "code": "1/0", "error": { "traceback": ["ZeroDivisionError: division by zero"] } });
    let cell = card_in(
        &grey(),
        "ipython",
        "x",
        &[],
        (ToolStatus::Failed, raised.clone()),
    );
    let raised_in = |cell: &Spans, fg| {
        cell.iter()
            .any(|(t, s)| t.contains("ZeroDivisionError") && s.fg == fg)
    };
    assert!(raised_in(&cell, tone), "{cell:?}");

    let spans = card_in(&theme(), "bash", command, &rows, done);
    assert!(carries(&spans, "\"^FAIL\"", Token::Str), "{spans:?}");
    assert!(
        carries(&spans, "'s/tests +23/tests +20/'", Token::Str),
        "{spans:?}"
    );
    assert!(
        spans
            .iter()
            .any(|(t, s)| t == "FAIL" && s.fg == Some(theme().error)),
        "{spans:?}"
    );
    let cell = card_in(&theme(), "ipython", "x", &[], (ToolStatus::Done, ran));
    assert!(carries(&cell, "import", Token::Keyword), "{cell:?}");
    let cell = card_in(&theme(), "ipython", "x", &[], (ToolStatus::Failed, raised));
    assert!(raised_in(&cell, Some(theme().error)), "{cell:?}");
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
    let spans = card_in(&theme(), "bash", POLL, &[], (ToolStatus::Done, json!({})));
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
fn a_grey_result_is_one_readable_tone_and_a_coloured_one_marks_its_verdicts() -> TestResult {
    let (theme, done) = (grey(), (ToolStatus::Done, json!({})));
    let full = card_in(&self::theme(), "bash", "just check", &GATE, done.clone());
    let fg = |text: &str| {
        full.iter()
            .find(|(t, _)| t.trim() == text)
            .and_then(|(_, s)| s.fg)
    };
    let marks = [fg("FAIL"), fg("error"), fg("warning"), fg("ok")];
    let want = [theme.error, theme.error, theme.warning, theme.success].map(Some);
    assert_eq!(marks, want, "{full:?}");
    assert!(
        pathed(&full, "crates/console/src/render.rs:781:22"),
        "{full:?}"
    );
    let spans = card_in(&theme, "bash", "just check", &GATE, done.clone());
    let tone = theme.tool_text().fg;
    for row in GATE {
        assert!(
            spans.iter().any(|(t, s)| t == row && s.fg == tone),
            "{row}: {spans:?}"
        );
    }
    let summary = spans
        .iter()
        .find(|(t, _)| t.contains("ok. 170 passed; 0 failed"));
    let Some(Color::Rgb(r, g, b)) = summary.and_then(|(_, s)| s.fg) else {
        return Err(format!("the passing summary is split or uncoloured: {spans:?}").into());
    };
    let clear = yi_tui::colors::contrast(Color::Rgb(r, g, b), Color::Rgb(0x22, 0x24, 0x36))
        .ok_or("RGB contrast unavailable")?;
    assert!(clear >= 7.0, "a result row is {clear:.1}:1 on the ground");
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
        &theme(),
        "bash",
        "S=$(git rev-parse HEAD); ~/go/bin/fgj api",
        &[],
        done,
    );
    let inside = spans.iter().find(|(t, _)| t.contains("rev-parse HEAD"));
    assert_eq!(
        inside.and_then(|(_, s)| s.fg),
        Some(theme().text),
        "{spans:?}"
    );
    assert!(carries(&spans, "~/go/bin/fgj", Token::Command), "{spans:?}");
}

/// Dies with a tool result coloured out of the box, which is what the shipped default turns off.
#[test]
fn a_fresh_config_colours_a_call_and_greys_its_result() {
    let theme = yi_tui::theme_file::startup(Some(&yi_types::config::ThemeConfig::default()));
    assert!(theme.call_color, "a call is coloured unset");
    assert!(!theme.result_color, "a result is grey unset");
}

/// Dies with the older single switch greying the call too, which left a user who set it for grey
/// results with a grey call that the settings row said was on.
#[test]
fn the_old_single_switch_leaves_the_call_coloured() {
    let config = yi_types::config::ThemeConfig {
        tool_color: Some(false),
        ..yi_types::config::ThemeConfig::default()
    };
    let theme = yi_tui::theme_file::startup(Some(&config));
    assert!(theme.call_color, "a call keeps its own colour");
    assert!(!theme.result_color, "the result stays grey");
}

/// Dies with a hit on a Makefile printing as prose, its location grey too, which is what the dot
/// test did to every file the pack knows by name and has no extension for.
#[test]
fn a_hit_on_a_file_without_an_extension_keeps_its_location_and_its_grammar() {
    let spans = done(
        "bash",
        "rg -n 'CFLAGS' Makefile",
        &["Makefile:12:CFLAGS := -O2"],
    );
    assert!(
        spans
            .iter()
            .any(|(text, style)| text == "Makefile:12" && style.fg == Some(theme().cyan)),
        "{spans:?}"
    );
    assert!(
        spans
            .iter()
            .any(|(_, style)| style.fg.is_some() && style.fg != Some(theme().text)),
        "{spans:?}"
    );
}

/// Dies with a directory named `go` reading as the Go grammar, which is what dropping the dot
/// test outright would do to every argument that shares an extension.
#[test]
fn a_hit_on_a_directory_that_shares_a_grammars_extension_stays_prose() {
    let spans = done("bash", "rg -n 'x' go", &["go:12:package main"]);
    assert!(
        !spans
            .iter()
            .any(|(text, style)| text.starts_with("go:") && style.fg == Some(theme().cyan)),
        "{spans:?}"
    );
}

/// Dies with `git log -p` printing its patch in one tone, which is what reading only a result's
/// first row did to every patch with a `commit` line in front of it.
#[test]
fn a_result_with_a_preamble_still_finds_its_grammar() {
    let spans = done(
        "bash",
        "git log -p -1",
        &[
            "commit 6cb476b59",
            "diff --git a/x.rs b/x.rs",
            "--- a/x.rs",
            "+++ b/x.rs",
            "@@ -1 +1 @@",
            "-let a = 1;",
            "+let a = 2;",
        ],
    );
    assert!(
        spans
            .iter()
            .any(|(text, style)| text == "-let a = 1;" && style.fg == Some(theme().error)),
        "{spans:?}"
    );
}

/// Dies with a read row dropped from the card, which is what a padded line number did to it.
#[test]
fn a_padded_read_row_is_drawn_not_dropped() {
    let spans = done(
        "read",
        "crates/tui/src/lib.rs",
        &["  832:let x = 1;", "833:}"],
    );
    let text: String = spans.iter().map(|(text, _)| text.as_str()).collect();
    assert!(text.contains("let x = 1;"), "{spans:?}");
}

/// Dies with one unparsed row inside a search reading plainer than the rows around it.
#[test]
fn a_row_no_shape_matches_keeps_the_blocks_grammar() {
    let spans = done(
        "grep",
        "impl Palette",
        &["[crates/tui/src/lib.rs#1]", "impl Palette {"],
    );
    let keyword = theme().syntax_style(Token::Keyword).fg;
    assert!(
        spans
            .iter()
            .any(|(text, style)| text == "impl" && style.fg == keyword),
        "{spans:?}"
    );
}

/// Dies with a row of a result vanishing from the card: a padded line number once did exactly
/// that, and the whole suite noticed nothing because every case fed the shape it expected.
fn core_of(row: &str) -> String {
    let trimmed = row.trim();
    if let Some(stripped) = trimmed.strip_prefix('[') {
        return stripped.split('#').next().unwrap_or(trimmed).to_owned();
    }
    for (at, ch) in trimmed.char_indices() {
        if at == 0 {
            continue;
        }
        let digits = trimmed[..at].bytes().all(|b| b.is_ascii_digit());
        if !digits {
            break;
        }
        if ch == ':' || ch == '-' {
            return trimmed[at + 1..].to_owned();
        }
    }
    trimmed.to_owned()
}

#[test]
fn every_row_a_card_is_given_reaches_the_screen() {
    let cases: [(&str, &str, &[&str]); 4] = [
        (
            "read",
            "crates/tui/src/lib.rs",
            &["  4:pub fn main() {", "5:let n = 1;", "… 22 more lines"],
        ),
        (
            "grep",
            "fn new",
            &[
                "[crates/tui/src/lib.rs#1]",
                "19-impl Palette {",
                "20:    pub fn new() -> Self {",
                " --",
            ],
        ),
        (
            "bash",
            "git log -p -1",
            &[
                "commit 6cb476b59",
                "diff --git a/x.rs b/x.rs",
                "@@ -1 +1 @@",
                "-let a = 1;",
                "+let a = 2;",
            ],
        ),
        (
            "bash",
            "echo hi",
            &["wrote crates/tui/src/highlight.rs", "plain row, no grammar"],
        ),
    ];
    for (name, arg, rows) in cases {
        let spans = done(name, arg, rows);
        let text: String = spans.iter().map(|(t, _)| t.as_str()).collect();
        for row in rows {
            let core = core_of(row);
            if core.trim().is_empty() {
                continue;
            }
            assert!(
                text.contains(core.trim()),
                "{name}: lost {row:?} (looking for {core:?}) in {text}"
            );
        }
    }
}

/// A real workload: 62 cards of twelve rows each, read out of this repository's own source, so
/// the fixture is a file's real shape and not something invented to make the number small.
fn workload() -> std::io::Result<Vec<ToolCell>> {
    let mut cells = Vec::new();
    for name in [
        "crates/tui/src/highlight.rs",
        "crates/tui/src/result_paint.rs",
        "crates/tui/src/cell.rs",
    ] {
        let path = format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR"));
        let source = std::fs::read_to_string(&path)?;
        for (index, chunk) in source.lines().collect::<Vec<_>>().chunks(12).enumerate() {
            let preview = chunk
                .iter()
                .enumerate()
                .map(|(at, row)| format!("{}:{}", index * 12 + at + 1, row))
                .collect::<Vec<_>>();
            cells.push(ToolCell {
                name: "read".to_owned(),
                call_id: format!("{name}-{index}"),
                status: ToolStatus::Done,
                summary: ToolCell::summary_of("read", name),
                digest: None,
                preview,
                elapsed_ms: 0,
                calls: 1,
                details: json!({}),
            });
        }
    }
    Ok(cells)
}

/// Dies with a card's paint growing past the budget this run measured: a paint cost is a number,
/// not a feeling that the transcript is slow.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_frame_paints_within_the_budget() -> Result<(), Box<dyn std::error::Error>> {
    let cells = workload()?;
    let theme = theme();
    let mut slowest = std::time::Duration::ZERO;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for cell in &cells {
            let _ = Cell::Tool(cell.clone()).lines(100, &theme, TranscriptMode::Verbose, 0);
        }
        slowest = slowest.max(start.elapsed());
    }
    let rows: usize = cells.iter().map(|cell| cell.preview.len()).sum();
    println!(
        "painted {} cards, {} rows, slowest of five {:?}",
        cells.len(),
        rows,
        slowest
    );
    // Dist profile, this machine: 258.6 ms for 2070 rows, so the ceiling is 1.55x that reading.
    // Raise it only with a new measurement in this comment, and say why it moved.
    assert!(
        slowest < std::time::Duration::from_millis(400),
        "paint regressed: {slowest:?} for {} rows",
        rows
    );
    Ok(())
}
