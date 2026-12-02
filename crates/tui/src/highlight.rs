use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::colors::{ColorTier, Over, Theme};

/// A line longer than this is generated, not written, and colouring it costs
/// more than reading it is worth.
const LINE_CAP: usize = 4_096;

type CachedCommand = (String, String, u64, Style, Vec<Span<'static>>);

#[derive(Default)]
pub(crate) struct CommandCache(pub(crate) Option<CachedCommand>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    Str,
    Number,
    Keyword,
    Type,
    Function,
    Variable,
    Deleted,
    Flag,
    Operator,
    Command,
}

#[derive(Clone)]
pub struct Lang {
    state: ParseState,
    stack: ScopeStack,
    /// A parse error leaves the incremental state no longer describing the text, so colour
    /// stops for the rest of the block rather than painting the wrong words as keywords.
    poisoned: bool,
    infer: bool,
    shell: bool,
}

impl Lang {
    fn new(syntax: &SyntaxReference) -> Self {
        Self {
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
            poisoned: false,
            infer: INFERRED.contains(&syntax.name.as_str()),
            shell: syntax.scope.build_string().starts_with("source.shell"),
        }
    }

    pub fn poisoned(&self) -> bool {
        self.poisoned
    }
}

const INFERRED: [&str; 15] = [
    "Rust",
    "Go",
    "Java",
    "Kotlin",
    "Swift",
    "JavaScript",
    "TypeScript",
    "TypeScriptReact",
    "C",
    "C++",
    "C#",
    "Python",
    "Scala",
    "Groovy",
    "Objective-C",
];

/// bat's set as `build.rs` cut it, since syntect's has no TOML or TypeScript; inflated off startup.
fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(|| {
        let _span = yi_types::trace::span("tui.load_syntaxes");
        let dump: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grammars.packdump"));
        syntect::dumps::from_reader(dump).unwrap_or_default()
    })
}

/// Loads common grammars off-thread: syntect's first line of one cost 55-370 ms in a frame.
pub fn prewarm() {
    let _ = std::thread::Builder::new()
        .name("yi-highlight-warm".to_owned())
        .spawn(|| {
            let _span = yi_types::trace::span("tui.highlight_prewarm");
            for (name, sample) in [
                (
                    "rs",
                    "//! d\n#[derive(Debug)]\npub struct S<'a> { x: &'a str }\n\
                     impl<T: Clone> Tr for S<T> where T: Send {\n    /// d\n\
                     pub async fn f(&mut self) -> Result<u8, E> {\n\
                     let v = vec![1_u8, 0x2]; /* b */ // c\n\
                     match v.get(0) { Some(n) if *n > 1 => Ok(*n), _ => Err(\"e\".into()) }\n\
                     let c = |a: u8| -> u8 { a as u8 };\n    }\n}\n\
                     use std::io::{self, Write};\nconst X: &str = r#\"raw\"#;\n\
                     macro_rules! m { ($e:expr) => { $e }; }",
                ),
                ("py", "def f(x):\n    return f\"{x}\"  # c"),
                ("ts", "const x: number = f(`a${b}`); // c"),
                ("js", "export const x = () => ({ a: 1 });"),
                ("sh", "for f in *; do echo \"$f\"; done # c"),
                ("json", "{\"a\": [1, true, null]}"),
                ("toml", "[a]\nb = \"c\" # d"),
                ("yaml", "a:\n  - b: 'c' # d"),
                (
                    "md",
                    "# h\n- `x` **y** _z_ [l](u)\n> q\n\n| a | b |\n|---|---|\n\
                     1. i\n```rust\nlet x = 1;\n```",
                ),
                ("diff", "@@ -1 +1 @@\n-a\n+b"),
            ] {
                if let Some(mut lang) = lang_for(name) {
                    for line in sample.lines() {
                        let _ = tokens(line, &mut lang);
                    }
                }
            }
        });
}

/// Scope prefixes, most specific first. `storage.type.numeric` is a literal's suffix and
/// belongs to its number; every other `storage` is a keyword, as Rust scopes `let` and `usize`.
fn scope_table() -> &'static [(Scope, Token)] {
    static TABLE: OnceLock<Vec<(Scope, Token)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        [
            ("comment", Token::Comment),
            ("markup.inserted", Token::Str),
            ("markup.deleted", Token::Deleted),
            ("meta.diff.range", Token::Function),
            ("meta.diff.header", Token::Keyword),
            ("markup.heading", Token::Type),
            ("markup.raw", Token::Str),
            ("string", Token::Str),
            ("constant.character.escape", Token::Str),
            (
                "constant.numeric.integer.decimal.file-descriptor",
                Token::Operator,
            ),
            ("constant.numeric", Token::Number),
            ("storage.type.numeric", Token::Number),
            ("constant", Token::Keyword),
            ("keyword.operator", Token::Operator),
            ("keyword.control.regexp", Token::Operator),
            ("keyword", Token::Keyword),
            ("storage", Token::Keyword),
            ("entity.name.function", Token::Function),
            ("support.function", Token::Function),
            ("support.macro", Token::Function),
            ("variable.function", Token::Function),
            ("variable.annotation", Token::Function),
            ("meta.annotation", Token::Function),
            ("entity.other.attribute-name", Token::Function),
            // JS and TS scope every plain identifier a variable: a wall of magenta.
            ("variable.other.readwrite.js", Token::Plain),
            ("variable.other.readwrite.ts", Token::Plain),
            ("variable.other.readwrite.tsx", Token::Plain),
            ("variable.other.object", Token::Plain),
            ("variable.other.property", Token::Plain),
            ("variable.other.constant.ts", Token::Plain),
            ("variable.other.constant.tsx", Token::Plain),
            ("variable.parameter.option", Token::Flag),
            ("meta.group.expansion.command", Token::Plain),
            ("variable", Token::Variable),
            ("entity.other.inherited-class", Token::Type),
            ("entity.name", Token::Type),
            ("support.type", Token::Type),
            ("support.class", Token::Type),
        ]
        .iter()
        .filter_map(|(text, token)| Scope::new(text).ok().map(|scope| (scope, *token)))
        .collect()
    })
}

/// A home path's `~` belongs to the word it opens, a command or an argument.
fn tilde() -> Option<Scope> {
    static TILDE: OnceLock<Option<Scope>> = OnceLock::new();
    *TILDE.get_or_init(|| Scope::new("variable.language.tilde").ok())
}

fn token_for(stack: &ScopeStack) -> Token {
    for scope in stack.as_slice().iter().rev() {
        if tilde().is_some_and(|tilde| tilde.is_prefix_of(*scope)) {
            continue;
        }
        if let Some((_, token)) = scope_table()
            .iter()
            .find(|(prefix, _)| prefix.is_prefix_of(*scope))
        {
            return *token;
        }
    }
    Token::Plain
}

/// A word operator such as Python's `and` reads as a keyword, and a shell's function is its command.
fn refined(token: Token, text: Option<&str>, shell: bool) -> Token {
    let wordy = || text.is_some_and(|text| text.trim_start().starts_with(char::is_alphabetic));
    match token {
        Token::Operator if wordy() => Token::Keyword,
        Token::Function if shell => Token::Command,
        other => other,
    }
}

/// Fence names models write that no grammar answers to by name or extension.
fn alias(name: &str) -> &str {
    match name {
        "shell" => "sh",
        "python3" | "ipython" => "py",
        "jsx" | "mjs" | "cjs" => "js",
        "mts" | "cts" => "ts",
        "jsonc" | "jsonl" | "json5" => "json",
        "conf" | "editorconfig" => "ini",
        "golang" => "go",
        "csharp" => "cs",
        "containerfile" => "dockerfile",
        other => other,
    }
}

pub fn lang_for(name: &str) -> Option<Lang> {
    let set = syntaxes();
    let name = name
        .rsplit(['.', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let name = alias(&name);
    let syntax = set
        .find_syntax_by_token(name)
        .or_else(|| set.find_syntax_by_extension(name))?;
    Some(Lang::new(syntax))
}

pub fn lang_for_first_line(line: &str) -> Option<Lang> {
    let syntax = syntaxes().find_syntax_by_first_line(line)?;
    Some(Lang::new(syntax))
}

impl Theme {
    /// Invariant: the built-in dark truecolor code colours sit 12 Oklab units apart and 7:1 on
    /// TokyoNight Moon's ground, measured; a slot a theme file set wins over them.
    fn code(&self, slot: Over, role: Color, tuned: u32) -> Color {
        let [_, r, g, b] = tuned.to_be_bytes();
        let built_in = self.tier == ColorTier::TrueColor && self.dark;
        let ours = if built_in { Color::Rgb(r, g, b) } else { role };
        self.from_file(slot).unwrap_or(ours)
    }

    /// Foreground and bold only: a background would fight the diff tint it
    /// renders inside, and terminals render italic and underline least alike.
    pub fn syntax_style(&self, token: Token) -> Style {
        let (plain, bold) = (
            Style::default(),
            Style::default().add_modifier(Modifier::BOLD),
        );
        let name = self.code(Over::SyntaxFunction, self.accent, 0x4e_bd_f7);
        let word = |slot| self.code(slot, self.magenta, 0xee_95_d1);
        match token {
            Token::Plain => plain.fg(self.text),
            Token::Comment => self.file_or(Over::SyntaxComment, self.dim_style()),
            Token::Str => plain.fg(self.code(Over::SyntaxString, self.success, 0x5e_c3_86)),
            Token::Number => plain.fg(self.code(Over::SyntaxNumber, self.orange, 0xfb_9d_59)),
            Token::Keyword => plain.fg(word(Over::SyntaxKeyword)),
            Token::Type => bold.fg(self.code(Over::SyntaxType, self.teal, 0x68_ee_ba)),
            Token::Function => plain.fg(name),
            Token::Variable => plain.fg(word(Over::SyntaxVariable)),
            Token::Deleted => plain.fg(self.error),
            Token::Flag => plain.fg(self.code(Over::Warning, self.warning, 0xe7_da_8b)),
            Token::Operator => plain.fg(self.code(Over::Muted, self.muted, 0x9a_a5_ce)),
            Token::Command => bold.fg(name),
        }
    }
}

/// Advances the parse, so the next line resumes where this one left off. The cap drops a
/// generated line's runs, never its parse, or a later line resumes from a stale state.
pub fn tokens(line: &str, lang: &mut Lang) -> Vec<(usize, usize, Token)> {
    if lang.poisoned {
        return Vec::new();
    }
    let owned = format!("{line}\n");
    let parsing = yi_types::trace::span("tui.highlight_line");
    let parsed = lang.state.parse_line(&owned, syntaxes());
    drop(parsing);
    let Ok(ops) = parsed else {
        lang.poisoned = true;
        return Vec::new();
    };
    let mut out: Vec<(usize, usize, Token)> = Vec::new();
    let mut cursor = 0_usize;
    for (offset, op) in ops {
        let end = offset.min(line.len());
        if end > cursor {
            let token = refined(token_for(&lang.stack), line.get(cursor..end), lang.shell);
            if token != Token::Plain {
                out.push((cursor, end, token));
            }
        }
        cursor = cursor.max(end);
        if lang.stack.apply(&op).is_err() {
            lang.poisoned = true;
            return Vec::new();
        }
    }
    if cursor < line.len() {
        let token = refined(token_for(&lang.stack), line.get(cursor..), lang.shell);
        if token != Token::Plain {
            out.push((cursor, line.len(), token));
        }
    }
    if line.len() > LINE_CAP {
        return Vec::new();
    }
    if lang.infer {
        out = with_inferred(line, out);
    }
    merge(out)
}

fn with_inferred(line: &str, runs: Vec<(usize, usize, Token)>) -> Vec<(usize, usize, Token)> {
    let mut out = Vec::with_capacity(runs.len());
    let mut cursor = 0_usize;
    for run in runs
        .into_iter()
        .chain(std::iter::once((line.len(), line.len(), Token::Plain)))
    {
        let bytes = line.as_bytes();
        let mut at = cursor;
        while at < run.0 {
            let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii();
            let starts = bytes
                .get(at)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_' || !b.is_ascii())
                && (at == 0 || !bytes.get(at - 1).copied().is_some_and(word));
            if !starts {
                at += 1;
                continue;
            }
            let end = (at..run.0)
                .find(|index| !bytes.get(*index).copied().is_some_and(word))
                .unwrap_or(run.0);
            let text = line.get(at..end).unwrap_or_default();
            let token = if bytes.get(end) == Some(&b'(') {
                Token::Function
            } else if text.starts_with(|c: char| c.is_ascii_uppercase())
                && text.contains(|c: char| c.is_ascii_lowercase())
            {
                Token::Type
            } else {
                Token::Plain
            };
            if token != Token::Plain {
                out.push((at, end, token));
            }
            at = end;
        }
        if run.0 < run.1 {
            out.push(run);
        }
        cursor = cursor.max(run.1);
    }
    out
}

/// Adjacent runs of one kind are one span: the grammar splits an identifier
/// from its scope operator, and the reader wants the word.
fn merge(runs: Vec<(usize, usize, Token)>) -> Vec<(usize, usize, Token)> {
    let mut out: Vec<(usize, usize, Token)> = Vec::with_capacity(runs.len());
    for (start, end, token) in runs {
        match out.last_mut() {
            Some(last) if last.2 == token && last.1 == start => last.1 = end,
            _ => out.push((start, end, token)),
        }
    }
    out
}

fn inked(token: Token, theme: &Theme, base: Style) -> Style {
    let ink = theme.syntax_style(token);
    let style = ink.fg.map_or(base, |color| base.fg(color));
    style.patch(Style::default().add_modifier(ink.add_modifier))
}

/// Invariant: `shown` is `source` with each run of whitespace made one space, so a command drawn
/// on one row is still read on its own lines: a heredoc ends at its tag, a comment at its line.
pub fn flat_spans(
    source: &str,
    shown: &str,
    lang: &mut Lang,
    theme: &Theme,
    base: Style,
) -> Vec<Span<'static>> {
    let mut kinds: Vec<Token> = Vec::new();
    let mut gap = false;
    // Incident: each line costs the grammar about 90 us, so a clipped head reads only its rows.
    let wanted = shown.chars().count();
    for line in source.lines() {
        if kinds.len() >= wanted {
            break;
        }
        let runs = tokens(line, lang);
        let mut run = 0;
        for (at, ch) in line.char_indices() {
            if ch.is_whitespace() {
                gap = !kinds.is_empty();
                continue;
            }
            while runs.get(run).is_some_and(|(_, end, _)| *end <= at) {
                run += 1;
            }
            let hit = runs.get(run).filter(|(start, ..)| *start <= at);
            let token = hit.map_or(Token::Plain, |(.., token)| *token);
            if std::mem::take(&mut gap) {
                let joins = kinds.last() == Some(&token);
                kinds.push(if joins { token } else { Token::Plain });
            }
            kinds.push(token);
        }
        gap = !kinds.is_empty();
    }
    let mut out: Vec<(String, Token)> = Vec::new();
    for (ch, token) in shown
        .chars()
        .zip(kinds.into_iter().chain(std::iter::repeat(Token::Plain)))
    {
        match out.last_mut().filter(|(_, last)| *last == token) {
            Some((text, _)) => text.push(ch),
            None => out.push((ch.to_string(), token)),
        }
    }
    let ink = |token| match token {
        Token::Plain => base,
        token => inked(token, theme, base),
    };
    out.into_iter()
        .map(|(text, token)| Span::styled(text, ink(token)))
        .collect()
}

/// One line as styled spans. `base` carries what the caller already decided about the row —
/// the diff tint, a dim body — and each token adds only its foreground.
pub fn spans(line: &str, lang: &mut Lang, theme: &Theme, base: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut cursor = 0_usize;
    for (start, end, token) in tokens(line, lang) {
        if start > cursor
            && let Some(plain) = line.get(cursor..start)
        {
            out.push(Span::styled(plain.to_owned(), base));
        }
        if let Some(text) = line.get(start..end) {
            out.push(Span::styled(text.to_owned(), inked(token, theme, base)));
        }
        cursor = end;
    }
    if let Some(tail) = line.get(cursor..)
        && !tail.is_empty()
    {
        out.push(Span::styled(tail.to_owned(), base));
    }
    if out.is_empty() {
        out.push(Span::styled(line.to_owned(), base));
    }
    out
}
