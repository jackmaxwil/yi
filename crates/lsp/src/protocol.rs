//! The language-server messages this app sends and reads, hand-written over `serde_json`:
//! `Content-Length` framing, message kinds, file uris and UTF-16 positions.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::model::{RequestId, SyncKind};

/// The longest header line read; a server's headers are two short lines.
pub const MAX_HEADER: usize = 4096;
/// Header lines one message may carry before its blank line.
pub const MAX_HEADERS: usize = 16;
/// The largest body read: the cap the wire to Yi's server uses.
pub const MAX_BODY: usize = 32 << 20;

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("the server closed its output")]
    Eof,
    #[error("reading from the server failed: {0}")]
    Io(#[from] io::Error),
    #[error("a header line ran past {MAX_HEADER} bytes")]
    HeaderTooLong,
    #[error("a message carried more than {MAX_HEADERS} header lines")]
    TooManyHeaders,
    #[error("a message had no Content-Length")]
    NoLength,
    #[error("a message of {len} bytes is past the {MAX_BODY}-byte cap")]
    TooLarge { len: u64 },
    #[error("a message body was not JSON")]
    NotJson,
}

/// One message off `from`: its headers, then exactly its body. Nothing past a cap is
/// allocated; a body that is not JSON is consumed whole, so the stream stays in step.
pub fn read_message(from: &mut impl BufRead) -> Result<Value, ReadError> {
    let mut length = None;
    let mut line = Vec::new();
    for lines in 0.. {
        if lines >= MAX_HEADERS {
            return Err(ReadError::TooManyHeaders);
        }
        line.clear();
        let cap = u64::try_from(MAX_HEADER).unwrap_or(u64::MAX);
        let got = from.by_ref().take(cap).read_until(b'\n', &mut line)?;
        if got == 0 {
            return Err(ReadError::Eof);
        }
        if line.last() != Some(&b'\n') {
            return Err(if got < MAX_HEADER {
                ReadError::Eof
            } else {
                ReadError::HeaderTooLong
            });
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            break;
        }
        if let Some((name, value)) = text.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = Some(
                value
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| ReadError::NoLength)?,
            );
        }
    }
    let len = length.ok_or(ReadError::NoLength)?;
    if len > u64::try_from(MAX_BODY).unwrap_or(u64::MAX) {
        return Err(ReadError::TooLarge { len });
    }
    let mut body = Vec::new();
    from.by_ref().take(len).read_to_end(&mut body)?;
    if u64::try_from(body.len()).ok() != Some(len) {
        return Err(ReadError::Eof);
    }
    serde_json::from_slice(&body).map_err(|_| ReadError::NotJson)
}

/// `message` framed with its `Content-Length`.
pub fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

pub fn write_message(to: &mut impl Write, message: &Value) -> io::Result<()> {
    to.write_all(&frame(message))?;
    to.flush()
}

pub fn document_changes(old: &str, new: &str, kind: SyncKind) -> Value {
    if kind == SyncKind::Full {
        return json!([{"text": new}]);
    }
    let mut prefix = old
        .char_indices()
        .zip(new.char_indices())
        .find_map(|((old_at, old_char), (_, new_char))| (old_char != new_char).then_some(old_at))
        .unwrap_or_else(|| old.len().min(new.len()));
    let mut old_end = old.len();
    let mut new_end = new.len();
    let mut old_tail = old.char_indices().rev();
    let mut new_tail = new.char_indices().rev();
    while let (Some((old_at, old_char)), Some((new_at, new_char))) =
        (old_tail.next(), new_tail.next())
    {
        if old_char != new_char || old_at < prefix || new_at < prefix {
            break;
        }
        old_end = old_at;
        new_end = new_at;
    }
    // Invariant: a change never starts or ends inside a `\r\n`, which has one position, not two.
    let splits = |text: &str, at: usize| {
        text.get(..at).is_some_and(|left| left.ends_with('\r'))
            && text.get(at..).is_some_and(|right| right.starts_with('\n'))
    };
    if splits(old, prefix) || splits(new, prefix) {
        prefix = prefix.saturating_sub(1);
    }
    if splits(old, old_end) || splits(new, new_end) {
        (old_end, new_end) = (old_end.saturating_add(1), new_end.saturating_add(1));
    }
    let start = position_at(old, prefix);
    let end = position_at(old, old_end);
    json!([{
        "range": {"start": start, "end": end},
        "text": new.get(prefix..new_end).unwrap_or_default(),
    }])
}

fn position_at(text: &str, at: usize) -> Value {
    let mut line = 0_u64;
    let mut character = 0_u64;
    for c in text.get(..at).unwrap_or_default().chars() {
        if c == '\n' {
            line = line.saturating_add(1);
            character = 0;
        } else {
            character = character.saturating_add(u64::try_from(c.len_utf16()).unwrap_or(2));
        }
    }
    json!({"line": line, "character": character})
}

pub fn request(id: RequestId, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id.0, "method": method, "params": params})
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

pub fn answer(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub fn server_answer(id: Value, method: &str, params: &Value, root: &Path) -> Value {
    match method {
        "workspace/configuration" => {
            let items = params
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            answer(id, Value::Array(vec![Value::Null; items.min(256)]))
        }
        "workspace/workspaceFolders" => {
            let name = root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            answer(id, json!([{"uri": uri_of(root), "name": name}]))
        }
        _ => error(id, -32601, "method not found"),
    }
}

/// What a message off the server is. Fields this app does not read stay in the value.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// The answer to one of this app's requests: its result or the error's message.
    Answer {
        id: RequestId,
        result: Result<Value, String>,
        code: Option<i64>,
    },
    /// The server asks something of the app.
    Ask {
        id: Value,
        method: String,
        params: Value,
    },
    Note {
        method: String,
        params: Value,
    },
    /// Not a shape JSON-RPC has, or an answer to an id this app never used.
    Other,
}

pub fn classify(mut message: Value) -> Incoming {
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params = message
        .get_mut("params")
        .map(Value::take)
        .unwrap_or(Value::Null);
    let id = message.get_mut("id").map(Value::take);
    match (id, method) {
        (Some(id), Some(method)) => Incoming::Ask { id, method, params },
        (None, Some(method)) => Incoming::Note { method, params },
        (Some(id), None) => {
            let Some(id) = id.as_u64().map(RequestId) else {
                return Incoming::Other;
            };
            let mut code = None;
            let error = message.get_mut("error");
            let result = match error.filter(|error| !error.is_null()) {
                Some(error) => {
                    code = error.get("code").and_then(Value::as_i64);
                    Err(error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the server answered with an error")
                        .to_owned())
                }
                None => Ok(message
                    .get_mut("result")
                    .map(Value::take)
                    .unwrap_or_default()),
            };
            Incoming::Answer { id, result, code }
        }
        (None, None) => Incoming::Other,
    }
}

/// The `file://` uri of an absolute path, with every byte outside the unreserved set escaped.
pub fn uri_of(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The path a `file://` uri names on this machine; none for another scheme or host, or an escape
/// that is not two hex digits of UTF-8.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut it = rest.bytes();
    while let Some(byte) = it.next() {
        if byte == b'%' {
            let hex = [it.next()?, it.next()?];
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// The UTF-16 offset of character column `col` (from 0) on `line`; past the end, its end.
pub fn utf16_of(line: &str, col: usize) -> u64 {
    line.chars()
        .take(col)
        .map(|c| u64::try_from(c.len_utf16()).unwrap_or(2))
        .fold(0u64, u64::saturating_add)
}

/// The character column (from 0) of UTF-16 offset `at` on `line`. An offset inside a
/// surrogate pair counts its character as passed; past the end, the line's length.
pub fn char_of(line: &str, at: u64) -> usize {
    let mut units = 0u64;
    let mut col = 0usize;
    for c in line.chars() {
        if units >= at {
            break;
        }
        units = units.saturating_add(u64::try_from(c.len_utf16()).unwrap_or(2));
        col = col.saturating_add(1);
    }
    col
}

/// The byte offset in `line` of UTF-16 offset `at`, on a character boundary.
pub fn byte_of(line: &str, at: u64) -> usize {
    let col = char_of(line, at);
    line.char_indices()
        .nth(col)
        .map_or(line.len(), |(at, _)| at)
}

/// A protocol position `{line, character}` as numbers.
pub fn position(value: &Value) -> Option<(u64, u64)> {
    Some((
        value.get("line")?.as_u64()?,
        value.get("character")?.as_u64()?,
    ))
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io::Cursor;

    use super::*;

    const LINE: &str = "    let café = \"🦀\"; let x = 1;";

    #[test]
    fn a_character_column_past_an_astral_character_is_one_unit_further_in_utf16()
    -> Result<(), Box<dyn Error>> {
        assert_eq!(utf16_of(LINE, 24), 25);
        assert_eq!(char_of(LINE, 25), 24);
        assert_eq!(utf16_of(LINE, 11), 11);
        assert_eq!(char_of(LINE, 11), 11);
        assert_eq!(char_of(LINE, 99), LINE.chars().count());
        assert_eq!(LINE.get(byte_of(LINE, 25)..), Some("x = 1;"));
        Ok(())
    }

    #[test]
    fn two_messages_in_one_read_come_out_as_two() -> Result<(), Box<dyn Error>> {
        let mut bytes = frame(&json!({"id": 1, "result": null}));
        bytes.extend(frame(&json!({"method": "x", "params": {"é": 1}})));
        let mut from = Cursor::new(bytes);
        assert_eq!(
            classify(read_message(&mut from)?),
            Incoming::Answer {
                id: RequestId(1),
                result: Ok(Value::Null),
                code: None
            }
        );
        let second = classify(read_message(&mut from)?);
        assert_eq!(
            second,
            Incoming::Note {
                method: "x".into(),
                params: json!({"é": 1})
            }
        );
        assert!(matches!(read_message(&mut from), Err(ReadError::Eof)));
        Ok(())
    }

    #[test]
    fn a_length_past_the_cap_is_refused_before_it_is_read() -> Result<(), Box<dyn Error>> {
        let mut from = Cursor::new(b"Content-Length: 999999999999\r\n\r\n{}".to_vec());
        let got = read_message(&mut from);
        assert!(
            matches!(
                got,
                Err(ReadError::TooLarge {
                    len: 999_999_999_999
                })
            ),
            "{got:?}"
        );
        let mut long = vec![b'X'; MAX_HEADER + 10];
        long.push(b'\n');
        let got = read_message(&mut Cursor::new(long));
        assert!(matches!(got, Err(ReadError::HeaderTooLong)), "{got:?}");
        Ok(())
    }

    #[test]
    fn an_incremental_change_is_one_utf16_range_and_full_sync_stays_whole_text() {
        let old = "fn main() {\n    let café = \"🦀\"; let x = 1;\n}\n";
        let new = old.replace("x = 1", "y = 22");
        let change = document_changes(old, &new, SyncKind::Incremental);
        assert_eq!(change.pointer("/0/range/start/line"), Some(&json!(1)));
        assert_eq!(change.pointer("/0/range/start/character"), Some(&json!(25)));
        assert_eq!(change.pointer("/0/range/end/character"), Some(&json!(30)));
        assert_eq!(
            change.pointer("/0/text").and_then(Value::as_str),
            Some("y = 22")
        );
        let inserted = document_changes("a🦀b", "a🦀xb", SyncKind::Incremental);
        assert_eq!(
            inserted.pointer("/0/range/start/character"),
            Some(&json!(3))
        );
        assert_eq!(inserted.pointer("/0/range/end/character"), Some(&json!(3)));
        assert_eq!(
            inserted.pointer("/0/text").and_then(Value::as_str),
            Some("x")
        );
        let full = document_changes(old, &new, SyncKind::Full);
        assert_eq!(
            full.pointer("/0/text").and_then(Value::as_str),
            Some(new.as_str())
        );
        assert!(full.pointer("/0/range").is_none());
    }

    #[test]
    fn an_unknown_server_request_gets_method_not_found_not_a_success_envelope() {
        let answer = server_answer(
            json!("server-1"),
            "workspace/unknown",
            &json!({}),
            Path::new("/work"),
        );
        assert_eq!(answer.pointer("/error/code"), Some(&json!(-32601)));
        assert!(answer.get("result").is_none());
        let configuration = server_answer(
            json!("server-2"),
            "workspace/configuration",
            &json!({"items": [{"section": "a"}, {"section": "b"}]}),
            Path::new("/work"),
        );
        assert_eq!(configuration.pointer("/result/0"), Some(&Value::Null));
        assert_eq!(configuration.pointer("/result/1"), Some(&Value::Null));
        let folders = server_answer(
            json!("server-3"),
            "workspace/workspaceFolders",
            &Value::Null,
            Path::new("/work"),
        );
        assert_eq!(
            folders.pointer("/result/0/uri").and_then(Value::as_str),
            Some("file:///work")
        );
    }

    #[test]
    fn a_path_with_spaces_and_accents_round_trips_through_its_uri() -> Result<(), Box<dyn Error>> {
        let path = Path::new("/tmp/a b/café.rs");
        let uri = uri_of(path);
        assert_eq!(uri, "file:///tmp/a%20b/caf%C3%A9.rs"); // codespell:ignore caf
        assert_eq!(path_of(&uri).as_deref(), Some(path));
        Ok(())
    }
}
