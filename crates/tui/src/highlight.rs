use std::str::FromStr;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use syntect::parsing::{MatchPower, ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::colors::{ColorTier, Over, Theme};

/// A line longer than this is generated, not written, and the parse is the cost, not the spans:
/// syntect pays for every byte it reads, so a line past the cap is not parsed at all.
const LINE_CAP: usize = 16_384;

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
    shell: bool,
}

impl Lang {
    fn new(syntax: &SyntaxReference) -> Self {
        Self {
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
            poisoned: false,
            shell: syntax.scope.build_string().starts_with("source.shell"),
        }
    }

    pub fn poisoned(&self) -> bool {
        self.poisoned
    }
}

/// The grammars `build.rs` cut from bat's set, since syntect's own has no TOML or TypeScript.
const PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/grammars.packdump"));

/// Why the pack did not decode, kept for the one notice a session says about it.
static PACK_FAILURE: OnceLock<String> = OnceLock::new();

/// The embedded pack, or an empty set: a pack that stops decoding loses the colour, never the frame.
fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(|| {
        let _span = yi_types::trace::span("tui.load_syntaxes");
        match decode(PACK) {
            Ok(set) => set,
            Err(reason) => {
                let _ = PACK_FAILURE.set(reason);
                SyntaxSet::new()
            }
        }
    })
}

/// Decodes a packed set; public so a pack that stops decoding is a tested failure, not a default.
pub fn decode(dump: &[u8]) -> Result<SyntaxSet, String> {
    syntect::dumps::from_reader(dump).map_err(|error| error.to_string())
}

/// The one line a session start says when the pack did not decode; none when it did.
pub fn pack_notice() -> Option<String> {
    let _ = syntaxes();
    PACK_FAILURE.get().map(|reason| pack_notice_for(reason))
}

/// Invariant: a colour that silently stops is a lie about the file, so the reason names the effect.
pub fn pack_notice_for(reason: &str) -> String {
    format!("code colour is off: the grammar pack did not decode ({reason})")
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

/// Scope selectors per kind. `ScopeStack::does_match` scores a stack by depth and by length, so
/// the deepest and longest match wins: the ordering a hand table kept by row position.
fn selectors() -> &'static [(Token, ScopeStack)] {
    static TABLE: OnceLock<Vec<(Token, ScopeStack)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        [
            ("comment", Token::Comment),
            ("markup.deleted", Token::Deleted),
            ("markup.inserted", Token::Str),
            ("markup.raw", Token::Str),
            ("string", Token::Str),
            ("constant.character.escape", Token::Str),
            ("constant.numeric", Token::Number),
            ("storage.type.numeric", Token::Number),
            ("keyword.operator.word", Token::Keyword),
            ("keyword.operator", Token::Operator),
            ("keyword", Token::Keyword),
            ("storage", Token::Keyword),
            ("constant", Token::Keyword),
            ("entity.name.function", Token::Function),
            ("support.function", Token::Function),
            ("support.macro", Token::Function),
            ("variable.function", Token::Function),
            ("variable.annotation", Token::Function),
            ("meta.annotation", Token::Function),
            ("entity.other.attribute-name", Token::Function),
            ("variable.parameter.option", Token::Flag),
            // The JavaScript and TypeScript grammars scope every identifier a variable, which
            // reads as a wall of magenta; these rows keep those plain and nothing else.
            ("variable.other.readwrite.js", Token::Plain),
            ("variable.other.readwrite.ts", Token::Plain),
            ("variable.other.readwrite.tsx", Token::Plain),
            ("variable.other.object", Token::Plain),
            ("variable.other.property", Token::Plain),
            ("variable.other.constant.ts", Token::Plain),
            ("variable.other.constant.tsx", Token::Plain),
            ("meta.group.expansion.command", Token::Plain),
            ("variable", Token::Variable),
            ("markup.heading", Token::Type),
            ("entity.other.inherited-class", Token::Type),
            ("entity.name", Token::Type),
            ("support.type", Token::Type),
            ("support.class", Token::Type),
            ("meta.diff.range", Token::Function),
            ("meta.diff.header", Token::Keyword),
        ]
        .iter()
        .filter_map(|(text, token)| ScopeStack::from_str(text).ok().map(|stack| (*token, stack)))
        .collect()
    })
}

/// A home path's `~` belongs to the word it opens, a command or an argument.
fn tilde() -> Option<Scope> {
    static TILDE: OnceLock<Option<Scope>> = OnceLock::new();
    *TILDE.get_or_init(|| Scope::new("variable.language.tilde").ok())
}

fn token_for(stack: &ScopeStack) -> Token {
    let scopes = stack.as_slice();
    match tilde() {
        Some(tilde) if scopes.iter().any(|scope| tilde.is_prefix_of(*scope)) => {
            let kept: Vec<Scope> = scopes
                .iter()
                .copied()
                .filter(|scope| !tilde.is_prefix_of(*scope))
                .collect();
            best_match(&kept)
        }
        _ => best_match(scopes),
    }
}

fn best_match(scopes: &[Scope]) -> Token {
    let mut best: Option<(MatchPower, Token)> = None;
    for (token, selector) in selectors() {
        let Some(power) = selector.does_match(scopes) else {
            continue;
        };
        if best.as_ref().is_none_or(|(seen, _)| power > *seen) {
            best = Some((power, *token));
        }
    }
    best.map_or(Token::Plain, |(_, token)| token)
}

/// A shell's function scope is the command it names.
fn shell_command(token: Token, shell: bool) -> Token {
    match token {
        Token::Function if shell => Token::Command,
        other => other,
    }
}

/// Fence names models write that no grammar answers to, and the dotfile stems a reader names by
/// habit: `bashrc` is the shell, not an extension.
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
        "bashrc" | "zshrc" | "zprofile" | "profile" | "bash_profile" | "bash_aliases" => "sh",
        other => other,
    }
}

/// Whether the pack answers this extension or name at all, asked for a word that looks like a file.
pub fn names_grammar(token: &str) -> bool {
    !token.is_empty() && syntaxes().find_syntax_by_token(token).is_some()
}

/// Whether the pack names this file: `Makefile` is a file by its name, `go` is only an extension.
pub fn named_grammar(name: &str) -> bool {
    syntaxes()
        .syntaxes()
        .iter()
        .any(|syntax| syntax.name == name)
}

pub fn lang_for(name: &str) -> Option<Lang> {
    let set = syntaxes();
    let name = name.rsplit(['.', '/']).next().unwrap_or(name);
    if name.is_empty() {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    set.find_syntax_by_token(alias(&lower)).map(Lang::new)
}

/// The names of every grammar the pack ships, so a test walks the pack rather than a hand list.
pub fn shipped() -> Vec<&'static str> {
    syntaxes()
        .syntaxes()
        .iter()
        .map(|syntax| syntax.name.as_str())
        .collect()
}

/// A grammar by its own name: a table test names languages, not file extensions.
pub fn lang_named(name: &str) -> Option<Lang> {
    syntaxes().find_syntax_by_name(name).map(Lang::new)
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

/// Advances the parse, so the next line resumes where this one left off. A line past the cap is
/// not parsed at all: it draws plain and the state resets, which one row costs and no more.
pub fn tokens(line: &str, lang: &mut Lang) -> Vec<(usize, usize, Token)> {
    if lang.poisoned {
        return Vec::new();
    }
    if line.len() > LINE_CAP {
        lang.poisoned = true;
        crate::metrics::capped_line();
        return Vec::new();
    }
    crate::metrics::parsed();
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
            let token = shell_command(token_for(&lang.stack), lang.shell);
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
        let token = shell_command(token_for(&lang.stack), lang.shell);
        if token != Token::Plain {
            out.push((cursor, line.len(), token));
        }
    }
    merge(out)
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
