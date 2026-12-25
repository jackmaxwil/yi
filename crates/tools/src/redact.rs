use std::borrow::Cow;
use std::sync::LazyLock;

use regex::bytes::{Captures, Regex};

/// What a name has in it when its value is a secret whatever it looks like. `token` is not one: a
/// parser's tokens are `'if'` and `'('`.
macro_rules! names {
    () => {
        "secret|passw(?:or)?d|api_?key|access_?key|private_?key"
    };
}

/// Key-shaped tokens, named in the mark that replaces them. A value under a secret-looking name
/// needs 16 token characters, and a digit unless it is written as `.env` writes it (`NAME=v`).
const SHAPES: [(&str, &str); 9] = [
    (
        "private-key",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
    ),
    ("aws-key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    (
        "github-token",
        r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,})",
    ),
    ("api-key", r"\bsk-[A-Za-z0-9_-]{20,}"),
    ("slack-token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
    ("google-key", r"\bAIza[0-9A-Za-z_-]{35}"),
    (
        "jwt",
        r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
    ),
    (
        "authorization",
        r"(?i)\b(?:proxy-)?authorization\s*:\s*(?:(?:bearer|basic|token)\s+)?[A-Za-z0-9._~+/=-]{8,}",
    ),
    (
        "assigned-secret",
        concat!(
            r"(?i)\b(?P<name>[A-Z0-9_]*(?:token|",
            names!(),
            r#")[A-Z0-9_]*)["']?(?P<sep>\s*[=:]\s*)["']?(?P<value>[A-Za-z0-9_/+=-]{16,})"#
        ),
    ),
];

static COMPILED: LazyLock<Option<Vec<(&'static str, Regex)>>> = LazyLock::new(|| {
    SHAPES
        .iter()
        .map(|(name, pattern)| Regex::new(pattern).ok().map(|regex| (*name, regex)))
        .collect()
});

/// The words in quotes after such a name, with what a debugger puts between: a pointer, and the
/// letters of a string's kind. A string that was cut has no last quote.
static QUOTED: LazyLock<Option<regex::Regex>> = LazyLock::new(|| {
    let pattern = concat!(
        r"(?i)\b[A-Z0-9_]*(?:",
        names!(),
        r#")[A-Z0-9_]*["']?\s*[=:]\s*(?:0x[0-9a-f]+\s+)?[A-Z0-9]{0,2}"#,
        r#"(?:"((?:[^"\\]|\\.)+)|'((?:[^'\\]|\\.)+))"#
    );
    regex::Regex::new(pattern).ok()
});

/// Where `text` has a string of any length under a secret's name.
pub fn quoted_secrets(text: &str) -> Vec<std::ops::Range<usize>> {
    let hits = QUOTED.iter().flat_map(|regex| regex.captures_iter(text));
    hits.filter_map(|hit| hit.get(1).or_else(|| hit.get(2)))
        .map(|value| value.range())
        .collect()
}

/// A line longer than this is flushed in pieces, so a token can straddle the cut; a minified
/// bundle would otherwise be held in memory whole.
const LINE_CAP: usize = 1 << 20;

/// Secrets out of a byte stream before it is kept, a line at a time, so a kept file has the line
/// count the model saw and every `#L` pointer into it lands on the line it named.
pub struct Redactor {
    shapes: &'static [(&'static str, Regex)],
    line: Vec<u8>,
    in_key: bool,
}

impl Redactor {
    /// `None` when a pattern fails to build: a caller then keeps nothing rather than keep secrets.
    pub fn new() -> Option<Self> {
        Some(Self {
            shapes: COMPILED.as_deref()?,
            line: Vec::new(),
            in_key: false,
        })
    }

    /// Redacted bytes for every line `bytes` completed; an open line waits for its newline.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        for chunk in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(chunk);
            if self.line.ends_with(b"\n") || self.line.len() >= LINE_CAP {
                self.flush(out);
            }
        }
    }

    pub fn finish(mut self, out: &mut Vec<u8>) {
        self.flush(out);
    }

    fn flush(&mut self, out: &mut Vec<u8>) {
        let line = std::mem::take(&mut self.line);
        let (body, end) = match line.strip_suffix(b"\n") {
            Some(body) => (body, b"\n".as_slice()),
            None => (line.as_slice(), b"".as_slice()),
        };
        let key = has(body, b"PRIVATE KEY");
        let (begins, ends) = (
            key && has(body, b"-----BEGIN"),
            key && has(body, b"-----END"),
        );
        if self.in_key && !ends && armored(body) {
            out.extend_from_slice(&mark("private-key", body.len()));
        } else {
            self.in_key = begins && !ends;
            out.extend_from_slice(&redact_line(body, self.shapes));
        }
        out.extend_from_slice(end);
    }
}

/// A key block's body: base64 rows and `Name: value` headers. Any other line ends the block, so
/// a grep hit on a BEGIN line does not redact the rest of the output.
fn armored(line: &[u8]) -> bool {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let base64 = |byte: &u8| byte.is_ascii_alphanumeric() || b"+/=".contains(byte);
    let header = line
        .iter()
        .position(|byte| *byte == b':')
        .is_some_and(|at| {
            let name = line.get(..at).unwrap_or_default();
            !name.is_empty() && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        });
    line.iter().all(base64) || header
}

fn has(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn redact_line<'a>(line: &'a [u8], shapes: &[(&str, Regex)]) -> Cow<'a, [u8]> {
    let mut line = Cow::Borrowed(line);
    for (name, regex) in shapes {
        if regex.is_match(&line) {
            let marked = |hit: &Captures<'_>| {
                let all = hit.get(0).map_or(&[][..], |all| all.as_bytes());
                let named = hit.name("name").map(|name| name.as_bytes());
                let shell = hit.name("sep").is_some_and(|sep| sep.as_bytes() == b"=");
                let loud =
                    shell || named.is_none_or(|name| name.iter().any(u8::is_ascii_uppercase));
                let value = hit.name("value").map(|value| value.as_bytes());
                match value {
                    Some(value) if !loud && !value.iter().any(u8::is_ascii_digit) => all.to_vec(),
                    _ => mark(name, all.len()),
                }
            };
            line = Cow::Owned(regex.replace_all(&line, marked).into_owned());
        }
    }
    line
}

fn mark(name: &str, len: usize) -> Vec<u8> {
    format!("[redacted: {name}, {len} chars]").into_bytes()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretHit {
    pub kind: &'static str,
    pub start: usize,
    pub end: usize,
}

pub fn find_secrets(text: &str) -> Vec<SecretHit> {
    let mut hits = Vec::new();
    let Some(shapes) = COMPILED.as_ref() else {
        return Vec::new();
    };
    for (name, regex) in shapes {
        for captures in regex.captures_iter(text.as_bytes()) {
            let Some(full) = captures.get(0) else {
                continue;
            };
            let range = if *name == "assigned-secret" {
                captures
                    .name("value")
                    .map_or(full.range(), |hit| hit.range())
            } else {
                full.range()
            };
            if hits
                .iter()
                .any(|hit: &SecretHit| range.start < hit.end && hit.start < range.end)
            {
                continue;
            }
            hits.push(SecretHit {
                kind: name,
                start: range.start,
                end: range.end,
            });
        }
    }
    hits.sort_by_key(|hit| hit.start);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_finder_returns_a_value_span_for_a_pasted_token() {
        let token = format!("ghp_{}", "a".repeat(36));
        let hits = find_secrets(&format!("use {token}"));
        assert_eq!(hits.len(), 1);
        assert_eq!(&hits[0].kind, &"github-token");
        assert_eq!(hits[0].start, 4);
        assert_eq!(hits[0].end, 4 + token.len());
    }

    /// Dies with a pointer, a string's kind or a quote taken for the secret, or half a string left.
    #[test]
    fn a_string_under_a_secrets_name_is_found_whole() {
        for (text, held) in [
            ("db_password = 0x1f00 \"é\"", vec!["é"]),
            ("cfg = {secret: 'a b', \"apiKey\": b'c'}", vec!["a b", "c"]),
            ("passwd = 'it\\'s", vec!["it\\'s"]),
            ("secret = \"\"", vec![]),
            ("token = 'if', password = 12", vec![]),
        ] {
            let found = quoted_secrets(text).into_iter();
            let found: Vec<_> = found.filter_map(|at| text.get(at)).collect();
            assert_eq!(found, held, "{text}");
        }
    }
}
