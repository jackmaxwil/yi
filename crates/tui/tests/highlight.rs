use std::error::Error;

use ratatui::style::Style;
use serde_json::json;
use yi_tui::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme, srgb_linear};
use yi_tui::highlight::{Token, lang_for, spans, tokens};

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn kinds(line: &str, lang: &str) -> Vec<(String, Token)> {
    let Some(mut lang) = lang_for(lang) else {
        return Vec::new();
    };
    tokens(line, &mut lang)
        .into_iter()
        .filter_map(|(start, end, token)| line.get(start..end).map(|text| (text.to_owned(), token)))
        .collect()
}

/// The four kinds a reader actually uses to skim code. Getting a keyword and a
/// string confused is worse than no colour at all.
#[test]
fn a_line_of_rust_splits_into_the_kinds_that_matter() -> TestResult {
    let found = kinds("    let total = compute(42, \"tail\");", "rust");
    assert!(
        found.contains(&("let".to_owned(), Token::Keyword)),
        "{found:?}"
    );
    assert!(
        found.contains(&("compute".to_owned(), Token::Function)),
        "{found:?}"
    );
    assert!(
        found.contains(&("42".to_owned(), Token::Number)),
        "{found:?}"
    );
    assert!(
        found.contains(&("\"tail\"".to_owned(), Token::Str)),
        "{found:?}"
    );
    Ok(())
}

/// A `#` inside a string is not a comment, and a comment swallowing the rest of
/// a line it does not own is the most visible way a lexer can be wrong.
#[test]
fn a_comment_and_a_string_do_not_swallow_each_other() -> TestResult {
    let python = kinds("path = \"a#b\"  # trailing note", "python");
    assert!(
        python.contains(&("\"a#b\"".to_owned(), Token::Str)),
        "{python:?}"
    );
    assert!(
        python
            .iter()
            .any(|(text, token)| *token == Token::Comment && text.starts_with("# trailing")),
        "{python:?}"
    );

    // An escaped quote does not end the string.
    let rust = kinds("let s = \"a\\\"b\";", "rust");
    assert!(
        rust.contains(&("\"a\\\"b\"".to_owned(), Token::Str)),
        "{rust:?}"
    );
    Ok(())
}

/// Every spelling a fence carries in Yi's own transcripts must colour. The
/// grammars answer to a name or a file extension, so spellings like `python3`
/// or `jsonc` render plain without an alias.
#[test]
fn the_language_names_fences_actually_carry_all_resolve() -> TestResult {
    for name in [
        "rs",
        "rust",
        "py",
        "python",
        "python3",
        "ipython",
        "sh",
        "bash",
        "zsh",
        "shell",
        "json",
        "jsonc",
        "js",
        "jsx",
        "javascript",
        "ts",
        "tsx",
        "typescript",
        "toml",
        "swift",
        "kotlin",
        "dockerfile",
        "golang",
    ] {
        assert!(lang_for(name).is_some(), "{name} renders plain");
    }
    Ok(())
}

/// The shipped set is cut to the languages a coding agent quotes (build.rs), so each of those has
/// to survive the cut, grammars it embeds included, and one outside it has to render plain.
#[test]
fn the_cut_grammar_set_keeps_every_named_language() -> TestResult {
    for name in [
        "go",
        "java",
        "kt",
        "c",
        "cpp",
        "cs",
        "scala",
        "groovy",
        "m",
        "rb",
        "php",
        "yaml",
        "md",
        "html",
        "css",
        "sql",
        "makefile",
        "diff",
        "lua",
        "zig",
        "xml",
        "ini",
        "proto",
        "graphql",
        "nix",
        "cmake",
        "tf",
        "hs",
        "ex",
        "dart",
        ".env",
        ".gitignore",
        ".gitconfig",
    ] {
        assert!(lang_for(name).is_some(), "{name} renders plain");
    }
    let mut html = lang_for("html").ok_or("html missing")?;
    let embedded = tokens("<script>let n = 42;</script>", &mut html);
    assert!(
        embedded.iter().any(|run| run.2 == Token::Number),
        "{embedded:?}"
    );
    assert!(lang_for("jl").is_none(), "julia is outside the shipped set");
    Ok(())
}

/// A pattern needing a Unicode table vendor/syntect dropped aborts the process when its fence
/// renders; `just test` reruns this under yi-tui's own features, as the workspace links them all.
#[test]
fn every_shipped_grammar_pattern_compiles_on_the_linked_tables() -> TestResult {
    use syntect::parsing::syntax_definition::Pattern;
    let dump: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grammars.packdump"));
    let set: syntect::parsing::SyntaxSet = syntect::dumps::from_reader(dump)?;
    let mut compiled = 0;
    for grammar in set.into_builder().syntaxes() {
        for pattern in grammar
            .contexts
            .values()
            .flat_map(|context| &context.patterns)
        {
            let Pattern::Match(pattern) = pattern else {
                continue;
            };
            let source = pattern.regex.regex_str();
            let source = if pattern.has_captures {
                with_captures_filled(source)
            } else {
                source.to_owned()
            };
            if let Some(error) = syntect::parsing::Regex::try_compile(&source) {
                return Err(format!("{}: {source}: {error}", grammar.name).into());
            }
            compiled += 1;
        }
    }
    assert!(compiled > 5_000, "{compiled} patterns");
    Ok(())
}

/// Invariant: syntect fills each `\N` with the escaped text of capture N before it compiles the
/// pattern, by this same walk; any literal stands in for that text.
fn with_captures_filled(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut escaped = false;
    for c in source.chars() {
        match (escaped, c) {
            (true, digit) if digit.is_ascii_digit() => out.push('x'),
            (true, other) => {
                out.push('\\');
                out.push(other);
            }
            (false, '\\') => {}
            (false, other) => out.push(other),
        }
        escaped = c == '\\' && !escaped;
    }
    if escaped {
        out.push('\\');
    }
    out
}

/// An unknown fence language must render, not vanish or panic.
#[test]
fn an_unknown_language_is_declined_rather_than_guessed() -> TestResult {
    assert!(lang_for("brainfuck").is_none());
    assert!(lang_for("").is_none());
    // A console fence is a session dump, mostly program output. Borrowing the
    // sh grammar paints output words as commands, and one apostrophe in prose
    // opens a string the parser carries to the end of the block.
    assert!(lang_for("console").is_none());
    assert!(lang_for("crates/tui/src/cell.rs").is_some());
    Ok(())
}

/// The caller owns the row: a diff tint is a background, and a highlighter that
/// resets it would punch holes in the tint on every token.
#[test]
fn highlighting_keeps_the_background_the_caller_set() -> TestResult {
    let mut lang = lang_for("rust").ok_or("rust missing")?;
    let base = Style::default().bg(ratatui::style::Color::Rgb(0x21, 0x3A, 0x2B));
    let rendered = spans("let x = 1;", &mut lang, &theme(), base);
    assert!(rendered.len() > 1, "the line was tokenised");
    assert!(
        rendered.iter().all(|span| span.style.bg == base.bg),
        "{rendered:?}"
    );
    Ok(())
}

/// A generated line is not a line to read, and colouring it costs more than it
/// is worth.
#[test]
fn an_absurdly_long_line_is_left_plain() -> TestResult {
    let mut lang = lang_for("json").ok_or("json missing")?;
    let long = format!("\"{}\"", "a".repeat(20_000));
    assert!(tokens(&long, &mut lang).is_empty());
    let rendered = spans(&long, &mut lang, &theme(), Style::default());
    assert_eq!(rendered.len(), 1);
    Ok(())
}

#[test]
fn colour_continues_after_a_capped_line() -> TestResult {
    let mut lang = lang_for("rust").ok_or("rust missing")?;
    let long = "a".repeat(16_385);
    assert!(tokens(&long, &mut lang).is_empty());
    assert!(
        tokens("let x = 1;", &mut lang)
            .iter()
            .any(|run| run.2 == Token::Keyword)
    );

    let mut lang = lang_for("rust").ok_or("rust missing")?;
    assert!(
        tokens("/* comment", &mut lang)
            .iter()
            .any(|run| run.2 == Token::Comment)
    );
    assert!(tokens(&long, &mut lang).is_empty());
    assert!(
        tokens("still comment", &mut lang)
            .iter()
            .any(|run| run.2 == Token::Comment)
    );
    Ok(())
}

#[test]
fn line_cap_keeps_its_exact_boundary() -> TestResult {
    for len in [8_000, 16_384, 16_385] {
        let mut lang = lang_for("json").ok_or("json missing")?;
        let line = format!("\"{}\"", "a".repeat(len - 2));
        let coloured = tokens(&line, &mut lang)
            .iter()
            .any(|run| run.2 == Token::Str);
        assert_eq!(coloured, len <= 16_384, "{len} bytes");
    }
    Ok(())
}

/// The patch names its own file, so a diff body needs no language parameter —
/// and without one it would render as plain text inside its own tint.
#[test]
fn a_diff_body_is_highlighted_from_the_path_in_its_header() -> TestResult {
    let patch = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,1 @@\n-let a = 1;\n+let a = 2;\n";
    let lines =
        yi_tui::diffview::render(patch, 80, &theme(), yi_tui::diffview::DiffBudget::FULL, "");
    let keyword = theme().syntax_style(Token::Keyword);
    assert!(
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.content.as_ref() == "let" && span.style.fg == keyword.fg),
        "the diff body carries syntax colour"
    );
    Ok(())
}

/// A shell call names itself; `$ bash cargo test` says the word "bash" where
/// the command should be, and hides a nonzero exit entirely. The body's own
/// base style is the muted grey, so a token colour equal to it renders as no
/// colour at all — the flag has to leave that grey to have been highlighted.
#[test]
fn a_bash_cell_shows_the_command_and_its_exit() -> TestResult {
    let cell = ToolCell {
        name: "bash".to_owned(),
        call_id: String::new(),
        status: ToolStatus::Done,
        summary: ToolCell::summary_of("bash", "cargo test --workspace"),
        digest: Some("running 12 tests".to_owned()),
        preview: Vec::new(),
        elapsed_ms: 1_200,
        calls: 1,
        details: json!({ "exitCode": 1 }),
        pictures: Vec::new(),
    };
    let lines = Cell::Tool(cell).lines(100, &theme(), TranscriptMode::Normal, 0, "");
    let rendered: Vec<String> = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let joined = rendered.join("\n");
    assert!(joined.contains("$ cargo test --workspace"), "{joined}");
    assert!(!joined.contains("bash cargo"), "{joined}");
    assert!(joined.contains("exit 1"), "{joined}");
    assert!(!joined.contains('⏎'), "{joined}");
    assert!(joined.contains("1s"), "{joined}");
    let flag = lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .find(|span| span.content.trim() == "--workspace")
        .ok_or("no flag span")?;
    assert_ne!(flag.style.fg, Some(theme().muted), "{joined}");
    Ok(())
}

/// A lifetime never closes its quote; before the audit `<'a>` opened a
/// "string" that swallowed the rest of the row, which on generic-heavy Rust
/// was most rows. A real char literal still colours.
#[test]
fn a_lifetime_is_not_a_string_but_a_char_literal_is() -> TestResult {
    let generic = kinds("fn f<'a, 'b>(x: &'a str) -> &'b str {", "rust");
    assert!(
        generic.iter().all(|(_, token)| *token != Token::Str),
        "{generic:?}"
    );
    let ch = kinds("let c = 'x'; let nl = '\\n';", "rust");
    assert!(ch.contains(&("'x'".to_owned(), Token::Str)), "{ch:?}");
    assert!(ch.contains(&("'\\n'".to_owned(), Token::Str)), "{ch:?}");
    Ok(())
}

/// A block comment that closes on its own line owns only its span; the code
/// after it used to be swallowed to end of line.
#[test]
fn a_closed_block_comment_releases_the_rest_of_the_line() -> TestResult {
    let found = kinds("let a = 1; /* note */ let b = 2;", "rust");
    assert!(
        found.contains(&("/* note */".to_owned(), Token::Comment)),
        "{found:?}"
    );
    assert_eq!(
        found
            .iter()
            .filter(|(text, token)| text == "let" && *token == Token::Keyword)
            .count(),
        2,
        "{found:?}"
    );
    Ok(())
}

/// In shell `x#y` is a literal word, and a comment that swallowed a URL's
/// fragment ate the rest of the row. Python keeps the anywhere rule. The
/// shell comment that opens off whitespace is the one the grammar answers.
#[test]
fn a_shell_hash_mid_word_is_not_a_comment() -> TestResult {
    let shell = kinds("curl http://host/a#frag # note", "sh");
    assert!(
        shell
            .iter()
            .all(|(text, token)| *token != Token::Comment || text.starts_with("# note")),
        "{shell:?}"
    );
    let punctuated = kinds("echo hi; #note", "sh");
    assert!(
        punctuated
            .iter()
            .any(|(text, token)| *token == Token::Comment && text.starts_with("#note")),
        "{punctuated:?}"
    );
    let python = kinds("x=1#tight comment", "python");
    assert!(
        python
            .iter()
            .any(|(text, token)| *token == Token::Comment && text.starts_with("#tight")),
        "{python:?}"
    );
    Ok(())
}

/// A `$VAR` and a flag are most of what an ordinary shell command is made of,
/// and both rendered plain: the table answered `variable.function` and nothing
/// else under `variable`. The command name must keep the function colour it
/// already had, which only holds while the specific prefix stays listed first.
#[test]
fn a_shell_variable_and_a_flag_are_not_left_plain() -> TestResult {
    let found = kinds("curl -sSL $URL", "sh");
    assert!(
        found
            .iter()
            .any(|(text, token)| text.trim() == "-sSL" && *token == Token::Flag),
        "{found:?}"
    );
    assert!(
        found.contains(&("URL".to_owned(), Token::Variable)),
        "{found:?}"
    );
    assert!(
        found.contains(&("curl".to_owned(), Token::Command)),
        "{found:?}"
    );
    Ok(())
}

/// `Type` is claimed off an uppercase initial, which a SCREAMING_CASE constant
/// also has. Colouring `MAX_ROWS` as a type is a claim the scanner cannot make.
#[test]
fn an_all_caps_constant_is_not_a_type() -> TestResult {
    let mut lang = lang_for("rs").ok_or("no rust lang")?;
    let mut kinds = |line: &str| -> Vec<Token> {
        tokens(line, &mut lang)
            .into_iter()
            .map(|(_, _, kind)| kind)
            .collect()
    };
    assert!(
        !kinds("let n = MAX_ROWS;").contains(&Token::Type),
        "a constant is not a type"
    );
    assert!(
        kinds("let s: String = x;").contains(&Token::Type),
        "a mixed-case name still is"
    );
    Ok(())
}

/// The defect the hand-rolled scanner documented as "one mis-coloured row": a
/// block comment's body rendered as live code, and its closing delimiter as
/// nothing at all.
#[test]
fn a_block_comment_keeps_its_colour_past_the_row_that_opened_it() -> TestResult {
    let mut lang = lang_for("rust").ok_or("rust")?;
    let body = [
        "/* a block comment",
        "    let x = \"still comment\";",
        "    done */",
    ];
    for line in body {
        let found: Vec<Token> = tokens(line, &mut lang)
            .into_iter()
            .map(|(_, _, token)| token)
            .collect();
        assert!(
            found.iter().all(|token| *token == Token::Comment),
            "every row of a block comment is comment, got {found:?} for {line:?}"
        );
    }
    Ok(())
}

/// Python's triple quote is the multi-line construct Yi's own kernel cells are
/// written in, and the per-line scanner split it into a bogus empty string.
#[test]
fn a_triple_quoted_string_spans_its_rows() -> TestResult {
    let mut lang = lang_for("python").ok_or("python")?;
    let body = ["s = \"\"\"opening", "def not_a_def(): pass", "\"\"\""];
    let mut kinds = Vec::new();
    for line in body {
        kinds.push(
            tokens(line, &mut lang)
                .into_iter()
                .map(|(_, _, token)| token)
                .collect::<Vec<_>>(),
        );
    }
    let middle = kinds.get(1).ok_or("second row")?;
    assert!(
        middle.iter().all(|token| *token == Token::Str),
        "a docstring body is string, not code: {middle:?}"
    );
    Ok(())
}

/// Resuming a parse must equal parsing the body whole, or a scrolled transcript
/// and a fresh one disagree about the same text.
#[test]
fn resuming_a_parse_equals_parsing_it_whole() -> TestResult {
    let body = ["/* head", "mid", "*/ let a = 1;"];
    let mut split = lang_for("rust").ok_or("rust")?;
    let stepwise: Vec<_> = body.iter().map(|line| tokens(line, &mut split)).collect();
    let mut whole = lang_for("rust").ok_or("rust")?;
    let together: Vec<_> = body.iter().map(|line| tokens(line, &mut whole)).collect();
    assert_eq!(stepwise, together);
    Ok(())
}

fn tool_spans(name: &str, argument: &str, preview: &[&str]) -> Vec<(String, Style)> {
    let cell = ToolCell {
        name: name.to_owned(),
        call_id: String::new(),
        status: ToolStatus::Done,
        summary: ToolCell::summary_of(name, argument),
        digest: None,
        preview: preview.iter().map(|row| (*row).to_owned()).collect(),
        elapsed_ms: 0,
        calls: 1,
        details: json!({}),
        pictures: Vec::new(),
    };
    Cell::Tool(cell)
        .lines(100, &theme(), TranscriptMode::Verbose, 0, "")
        .iter()
        .flat_map(|line| line.spans.clone())
        .map(|span| (span.content.into_owned(), span.style))
        .collect()
}

fn carries(spans: &[(String, Style)], text: &str, token: Token) -> bool {
    let want = theme().syntax_style(token);
    spans
        .iter()
        .any(|(content, style)| content == text && style.fg == want.fg)
}

/// A read names the file it read, so its rows can carry the same colour the
/// diff of that same file already does.
#[test]
fn a_read_body_is_highlighted_from_its_own_path() -> TestResult {
    let spans = tool_spans("read", "src/lib.rs", &["1:let total = 1;"]);
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
    Ok(())
}

/// A search hit is a line lifted out of its file, so it is coloured by that file's language
/// from a fresh parse, and the path heading its group is styled as a path.
#[test]
fn a_grep_hit_is_coloured_from_its_own_path() -> TestResult {
    let spans = tool_spans("grep", "total", &["src/lib.rs:1:let total = 1;"]);
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
    Ok(())
}

/// A read with `ranges` prints two windows and says what it skipped between them. Carrying
/// the parse over the gap paints real code as comment, so the second window parses afresh.
#[test]
fn a_skipped_range_restarts_the_highlighting() -> TestResult {
    let spans = tool_spans(
        "read",
        "src/lib.rs",
        &[
            "1:/* opened here",
            "[lines 2-9 not shown]",
            "10:let total = 1;",
        ],
    );
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
    Ok(())
}

/// A long read reaches the transcript as head and tail with a marker between, so the tail
/// must not resume inside the docstring the head left open.
#[test]
fn an_elided_tail_restarts_the_highlighting() -> TestResult {
    let spans = tool_spans(
        "read",
        "report.py",
        &[
            "1:import sys",
            "2:HELP = \"\"\"",
            "\u{2026} 7 more lines",
            "12:for x in y",
        ],
    );
    assert!(carries(&spans, "import", Token::Keyword), "{spans:?}");
    assert!(carries(&spans, "for", Token::Keyword), "{spans:?}");
    Ok(())
}

/// The read tool clips an over-wide row, so a quote that closed on that line never reached
/// the parse; the row below it starts a fresh one rather than staying inside the string.
#[test]
fn a_clipped_row_restarts_the_highlighting() -> TestResult {
    let wide = format!("1:const B: &str = \"{}\u{2026}", "a".repeat(512));
    let spans = tool_spans("read", "src/lib.rs", &[&wide, "2:let total = 1;"]);
    assert!(carries(&spans, "let", Token::Keyword), "{spans:?}");
    Ok(())
}

/// A diff fence is the one place a model shows a change, and it rendered plain.
#[test]
fn a_diff_fence_colours_what_it_adds_and_removes() -> TestResult {
    assert!(kinds("-old", "diff").contains(&("-old".to_owned(), Token::Deleted)));
    assert!(kinds("+new", "diff").contains(&("+new".to_owned(), Token::Str)));
    Ok(())
}

/// Rust's grammar leaves type names and most calls unscoped; their shape still names them.
#[test]
fn an_unscoped_name_is_a_word() -> TestResult {
    let found = kinds("    let v: Vec<u8> = Self::bar(MAX);", "rust");
    assert!(
        found.contains(&("Vec".to_owned(), Token::Type)),
        "{found:?}"
    );
    // The pack scopes neither `bar` nor `MAX`, and a shape is not a scope.
    assert!(
        !found.contains(&("bar".to_owned(), Token::Function)),
        "{found:?}"
    );
    assert!(
        !found.contains(&("MAX".to_owned(), Token::Type)),
        "{found:?}"
    );
    // Plain text has no scopes to read: every word is a word.
    assert!(kinds("Hello World(", "txt").is_empty());
    Ok(())
}

/// syntect's own grammar set had no TOML, so every `Cargo.toml` a model quoted rendered plain.
#[test]
fn a_toml_fence_colours_its_keys_strings_and_comments() -> TestResult {
    let found = kinds("name = \"yi\" # the binary", "toml");
    assert!(
        found.contains(&("name".to_owned(), Token::Type)),
        "{found:?}"
    );
    assert!(
        found.contains(&("\"yi\"".to_owned(), Token::Str)),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|(text, token)| *token == Token::Comment && text.contains("binary")),
        "{found:?}"
    );
    Ok(())
}

/// TSX and the TypeScript object and property scopes painted every identifier magenta.
#[test]
fn typescript_leaves_plain_identifiers_plain() -> TestResult {
    for (line, lang) in [
        ("foo(bar, baz);", "tsx"),
        ("const foo = bar(baz, qux.quux);", "ts"),
    ] {
        let found = kinds(line, lang);
        assert!(
            !found.iter().any(|(_, token)| *token == Token::Variable),
            "{lang}: {found:?}"
        );
    }
    Ok(())
}

/// A call's shape is the whole identifier, not the ASCII tail after an accented capital.
#[test]
fn a_non_ascii_identifier_is_coloured_whole_or_not_at_all() -> TestResult {
    let found = kinds("let x = Überfoo(1);", "rust");
    assert!(
        !found.contains(&("berfoo".to_owned(), Token::Function)),
        "{found:?}"
    );
    Ok(())
}

/// Oklab, where equal distances look equally different; two units is the least the eye notices.
fn oklab([r, g, b]: [u8; 3]) -> [f64; 3] {
    let (r, g, b) = (srgb_linear(r), srgb_linear(g), srgb_linear(b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
    ]
}

/// The ground and text are TokyoNight Moon's, which the built-in palette is written for.
#[test]
fn the_built_in_code_colours_stay_apart_and_clear_of_the_ground() -> TestResult {
    let (ground, text) = ([0x22, 0x24, 0x36], [0xc8, 0xd3, 0xf5]);
    let contrast = |[r, g, b]: [u8; 3], [s, t, u]: [u8; 3]| {
        yi_tui::colors::contrast(
            ratatui::style::Color::Rgb(r, g, b),
            ratatui::style::Color::Rgb(s, t, u),
        )
        .ok_or("RGB contrast unavailable")
    };
    let theme = Theme::new(ColorTier::TrueColor, true);
    let rgb = |token| match theme.syntax_style(token).fg {
        Some(ratatui::style::Color::Rgb(r, g, b)) => Ok([r, g, b]),
        other => Err(format!("{token:?} is {other:?}")),
    };
    let kinds = [
        Token::Command,
        Token::Flag,
        Token::Str,
        Token::Variable,
        Token::Number,
        Token::Type,
    ];
    let mut colours = vec![("text".to_owned(), text)];
    for token in kinds {
        colours.push((format!("{token:?}"), rgb(token)?));
    }
    for (i, (name, colour)) in colours.iter().enumerate() {
        assert!(
            contrast(*colour, ground)? >= 7.0,
            "{name} on the ground: {}",
            contrast(*colour, ground)?
        );
        for (other, earlier) in colours.iter().take(i) {
            let gap = oklab(*colour)
                .iter()
                .zip(oklab(*earlier))
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt()
                * 100.0;
            assert!(gap >= 12.0, "{name} and {other} are {gap:.1} apart");
        }
    }
    let operator = rgb(Token::Operator)?;
    assert!(
        contrast(operator, ground)? >= 6.0 && contrast(operator, text)? > 1.3,
        "{operator:?}"
    );
    Ok(())
}

/// Dies with a read of a Nix, Terraform or Zig file drawing no colour, which the 44-entry
/// extension list did to every language it had never heard of.
#[test]
fn the_pack_names_the_files_a_reader_names() {
    for name in [
        "flake.nix",
        "main.tf",
        "x.proto",
        "x.zig",
        "Main.hs",
        "a.ex",
        "a.dart",
        "Makefile",
        "Dockerfile",
        ".bashrc",
        ".gitignore",
        "Cargo.toml",
        "src/lib.rs",
    ] {
        assert!(lang_for(name).is_some(), "{name} has no grammar");
    }
    assert!(yi_tui::highlight::named_grammar("Makefile"), "a name");
    assert!(!yi_tui::highlight::named_grammar("go"), "an extension only");
}

/// Dies with a pack that stops decoding drawing plain results and saying nothing about it.
#[test]
fn a_pack_that_does_not_decode_is_an_error_not_a_default() {
    assert!(
        yi_tui::highlight::decode(b"not a pack").is_err(),
        "a bad dump is an error"
    );
    assert!(
        yi_tui::highlight::pack_notice().is_none(),
        "the shipped pack decodes, so a session says nothing"
    );
    assert_eq!(
        yi_tui::highlight::pack_notice_for("bad magic"),
        "code colour is off: the grammar pack did not decode (bad magic)"
    );
}

/// One case per grammar the pack ships, keyed by the pack's own name. A grammar nobody wrote a
/// case for is a language whose colour is unverified, which is how eleven of them shipped broken.
const SNIPPETS: &[(&str, &str)] = &[
    ("Rust", "// c\npub fn main() { let n: u32 = 1; }"),
    ("Go", "// c\nfunc main() { n := 1 }"),
    ("Java", "// c\nclass A { int n = 1; }"),
    ("Kotlin", "// c\nfun main() { val n = 1 }"),
    ("Swift", "// c\nfunc main() { let n = 1 }"),
    ("JavaScript", "// c\nconst n = 1;"),
    ("TypeScript", "// c\nconst n: number = 1;"),
    ("TypeScriptReact", "// c\nconst A = () => <div>{1}</div>;"),
    ("C", "/* c */\nint main(void) { return 1; }"),
    ("C++", "// c\nint main() { return 1; }"),
    ("C#", "// c\nclass A { int N = 1; }"),
    ("Python", "# c\ndef main():\n    n = 1"),
    ("Scala", "// c\nobject A { val n = 1 }"),
    ("Groovy", "// c\ndef n = 1"),
    ("Objective-C", "// c\nint main() { return 1; }"),
    ("Ruby", "# c\ndef main\n  n = 1\nend"),
    ("PHP", "<?php\n// c\n$n = 1;"),
    ("Bash", "# c\nn=1\necho \"$n\""),
    ("JSON", "{\n  \"n\": 1\n}"),
    ("YAML", "# c\nn: 1"),
    ("TOML", "# c\nn = 1"),
    ("Markdown", "# Title\n\n`code` and **bold**\n"),
    ("HTML", "<!-- c -->\n<div id=\"a\">1</div>"),
    ("CSS", "/* c */\na { color: red; }"),
    ("SQL", "-- c\nSELECT 1 FROM t;"),
    ("Dockerfile", "# c\nFROM rust:1\nRUN echo 1"),
    ("Makefile", "# c\nn = 1\nall:\n\\techo $(n)"),
    ("Diff", "--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-old\n+new"),
    ("Lua", "-- c\nlocal n = 1"),
    ("Zig", "// c\npub fn main() void { const n = 1; }"),
    ("XML", "<!-- c -->\n<a n=\"1\"/>"),
    ("INI", "; c\n[main]\nn = 1"),
    ("Protocol Buffer", "// c\nmessage A { int32 n = 1; }"),
    ("GraphQL", "# c\ntype A { n: Int }"),
    ("Nix", "# c\n{ n = 1; }"),
    ("CMake", "# c\nset(N 1)"),
    ("Terraform", "# c\nresource \"a\" \"b\" { n = 1 }"),
    ("DotENV", "# c\nN=1"),
    ("Git Config", "# c\n[user]\n\\tname = x"),
    ("Git Ignore", "# c\n*.rs"),
    ("Haskell", "-- c\nmain = do\n  let n = 1"),
    ("Elixir", "# c\ndefmodule A do\n  def main, do: 1\nend"),
    ("Dart", "// c\nvoid main() { var n = 1; }"),
    ("Git Common", "# c\n[user]\n	name = x"),
    ("Graphviz (DOT)", "// c\ndigraph { a -> b }"),
    ("Javadoc", "/**\n * @param n the count\n */"),
    ("Regular Expressions (Javascript)", "^a+\\d{2}$"),
    ("Objective-C++", "// c\nint main() { return 1; }"),
    ("PHP Source", "<?php\n// c\n$n = 1;"),
    ("Regular Expressions (PHP)", "^a+\\d{2}$"),
    ("Regular Expressions (Python)", "^a+\\d{2}$"),
    ("R", "# c\nn <- 1"),
    ("Regular Expression", "^a+\\d{2}$"),
    ("Bourne Again Shell (bash)", "# c\nn=1\necho \"$n\""),
    ("Shell-Unix-Generic", "# c\nn=1\necho \"$n\""),
    ("commands-builtin-shell-bash", "# c\nn=1\necho \"$n\""),
    ("CMakeCommands", "message(STATUS \"n\")"),
    ("Protocol Buffer (TEXT)", "n: 1"),
    ("Puppet", "# c\nclass a { $n = 1 }"),
    ("Plain Text", "just words, no code"),
];

#[test]
fn every_grammar_the_pack_ships_colours_something() {
    let names = yi_tui::highlight::shipped();
    println!("{} grammars in the pack", names.len());
    let mut missing = Vec::new();
    let mut dead = Vec::new();
    let mut thin = Vec::new();
    for name in &names {
        let Some((_, snippet)) = SNIPPETS.iter().find(|(lang, _)| lang == name) else {
            missing.push(*name);
            continue;
        };
        let Some(mut lang) = yi_tui::highlight::lang_named(name) else {
            missing.push(*name);
            continue;
        };
        let mut found: Vec<Token> = Vec::new();
        for line in snippet.lines() {
            found.extend(
                tokens(line, &mut lang)
                    .into_iter()
                    .map(|(_, _, token)| token),
            );
        }
        // Plain Text and the embedded git helper carry no scopes of their own: a grammar that
        // joins that list without being one of these two has lost its colour.
        if ["Plain Text", "Git Common"].contains(name) {
            assert!(found.is_empty(), "{name} is not code: {found:?}");
            continue;
        }
        if found.is_empty() {
            dead.push(*name);
        }
        found.sort_by_key(|token| format!("{token:?}"));
        found.dedup();
        if found.len() < 2 {
            thin.push((*name, found));
        }
    }
    assert!(missing.is_empty(), "no case for {missing:?}");
    assert!(dead.is_empty(), "no token at all in {dead:?}");
    assert!(thin.is_empty(), "one token kind at most in {thin:?}");
}

/// Dies with a keyword and a string sharing a colour, which is what a 16-colour fallback risks.
#[test]
fn a_kind_keeps_a_distinct_colour_on_every_tier() {
    for (name, tier) in [
        ("truecolor", ColorTier::TrueColor),
        ("ansi256", ColorTier::Ansi256),
        ("ansi16", ColorTier::Ansi16),
    ] {
        let theme = Theme::new(tier, true);
        let keyword = theme.syntax_style(Token::Keyword).fg;
        let string = theme.syntax_style(Token::Str).fg;
        let comment = theme.syntax_style(Token::Comment).fg;
        assert_ne!(keyword, string, "{name}");
        assert_ne!(keyword, comment, "{name}");
        assert_ne!(string, comment, "{name}");
        for kind in [Token::Type, Token::Function, Token::Number, Token::Operator] {
            assert!(theme.syntax_style(kind).fg.is_some(), "{name} {kind:?}");
        }
    }
}
