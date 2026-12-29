use serde_json::{Map, Value};

fn escape_control(character: char, repaired: &mut String) {
    match character {
        '\u{8}' => repaired.push_str("\\b"),
        '\u{c}' => repaired.push_str("\\f"),
        '\n' => repaired.push_str("\\n"),
        '\r' => repaired.push_str("\\r"),
        '\t' => repaired.push_str("\\t"),
        other => {
            let code = other as u32;
            repaired.push_str(&format!("\\u{code:04x}"));
        }
    }
}

pub fn repair_json(json: &str) -> String {
    const VALID_ESCAPES: [char; 9] = ['"', '\\', '/', 'b', 'f', 'n', 'r', 't', 'u'];
    let characters: Vec<char> = json.chars().collect();
    let mut repaired = String::with_capacity(json.len());
    let mut in_string = false;
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if !in_string {
            repaired.push(character);
            if character == '"' {
                in_string = true;
            }
            index = index.saturating_add(1);
            continue;
        }
        if character == '"' {
            repaired.push(character);
            in_string = false;
            index = index.saturating_add(1);
            continue;
        }
        if character == '\\' {
            match characters.get(index.saturating_add(1)) {
                None => {
                    repaired.push_str("\\\\");
                    index = index.saturating_add(1);
                }
                Some('u') => {
                    let digits: String = characters
                        .iter()
                        .skip(index.saturating_add(2))
                        .take(4)
                        .collect();
                    if digits.len() == 4 && digits.chars().all(|d| d.is_ascii_hexdigit()) {
                        repaired.push_str("\\u");
                        repaired.push_str(&digits);
                        index = index.saturating_add(6);
                    } else {
                        repaired.push_str("\\\\");
                        index = index.saturating_add(1);
                    }
                }
                Some(next) if VALID_ESCAPES.contains(next) => {
                    repaired.push('\\');
                    repaired.push(*next);
                    index = index.saturating_add(2);
                }
                Some(_) => {
                    repaired.push_str("\\\\");
                    index = index.saturating_add(1);
                }
            }
            continue;
        }
        if character.is_control() {
            escape_control(character, &mut repaired);
        } else {
            repaired.push(character);
        }
        index = index.saturating_add(1);
    }
    repaired
}

pub fn parse_json_with_repair(json: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str(json).or_else(|error| {
        let repaired = repair_json(json);
        if repaired != json {
            serde_json::from_str(&repaired)
        } else {
            Err(error)
        }
    })
}

struct OpenContainer {
    closer: char,
    member_start: usize,
    colon: bool,
}

fn close_partial(json: &str) -> Option<String> {
    let mut stack: Vec<OpenContainer> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut dangling_key = false;
    let mut scalar_start = None;
    for (offset, character) in json.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
                dangling_key = stack
                    .last()
                    .is_some_and(|open| open.closer == '}' && !open.colon);
            }
            continue;
        }
        if matches!(character, '"' | '{' | '[' | ',' | ':' | '}' | ']') {
            scalar_start = None;
        } else if !character.is_whitespace() {
            scalar_start.get_or_insert(offset);
        }
        match character {
            '"' => {
                in_string = true;
                dangling_key = false;
            }
            '{' | '[' => {
                let closer = if character == '{' { '}' } else { ']' };
                stack.push(OpenContainer {
                    closer,
                    member_start: offset.saturating_add(1),
                    colon: false,
                });
                dangling_key = false;
            }
            ',' => {
                if let Some(open) = stack.last_mut() {
                    open.member_start = offset.saturating_add(1);
                    open.colon = false;
                }
                dangling_key = false;
            }
            ':' => {
                if let Some(open) = stack.last_mut() {
                    open.colon = true;
                }
                dangling_key = false;
            }
            '}' | ']' => {
                stack.pop();
                dangling_key = false;
            }
            other => {
                if !other.is_whitespace() {
                    dangling_key = false;
                }
            }
        }
    }
    let mut close_string = in_string;
    let mut end = json.len();
    if in_string {
        dangling_key = stack
            .last()
            .is_some_and(|open| open.closer == '}' && !open.colon);
        if escaped {
            end = end.saturating_sub(1);
        }
    } else {
        end = json.trim_end().len();
        // Incident: a call cut inside `true` or `-1.5` closed as invalid JSON, and every finished
        // argument vanished until the value was whole.
        if let Some(start) = scalar_start
            && serde_json::from_str::<Value>(json.get(start..end)?).is_err()
        {
            end = json.get(..start)?.trim_end().len();
        }
    }
    if dangling_key && let Some(open) = stack.last() {
        end = open.member_start.min(end);
        close_string = false;
    }
    let mut closed = String::with_capacity(end.saturating_add(9));
    closed.push_str(json.get(..end)?);
    closed.extend(close_string.then_some('"'));
    if closed.ends_with(',') {
        closed.pop();
    } else if closed.ends_with(':') {
        closed.push_str("null");
    }
    while let Some(open) = stack.pop() {
        closed.push(open.closer);
    }
    Some(closed)
}

pub fn parse_streaming_json(partial: &str) -> Map<String, Value> {
    if partial.trim().is_empty() {
        return Map::new();
    }
    let as_object = |value: Value| match value {
        Value::Object(object) => Some(object),
        _ => None,
    };
    if let Ok(value) = parse_json_with_repair(partial)
        && let Some(object) = as_object(value)
    {
        return object;
    }
    for candidate in [close_partial(partial), close_partial(&repair_json(partial))]
        .into_iter()
        .flatten()
    {
        if let Ok(value) = serde_json::from_str::<Value>(&candidate)
            && let Some(object) = as_object(value)
        {
            return object;
        }
    }
    Map::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_json_parses() {
        let parsed = parse_streaming_json(r#"{"a":1,"b":"x"}"#);
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn truncated_string_closes() {
        let parsed = parse_streaming_json(r#"{"cmd":"cargo te"#); // codespell:ignore te
        assert_eq!(parsed["cmd"], "cargo te"); // codespell:ignore te
    }

    #[test]
    fn a_call_that_ends_inside_its_last_key_keeps_the_completed_ones() {
        let with_colon = parse_streaming_json(r#"{"path":"a.rs","patch":"#);
        assert_eq!(with_colon.get("path"), Some(&Value::from("a.rs")));
        assert_eq!(with_colon.get("patch"), Some(&Value::Null));
        let bare_key = parse_streaming_json(r#"{"path":"a.rs","pat"#);
        assert_eq!(bare_key.get("path"), Some(&Value::from("a.rs")));
        assert_eq!(bare_key.len(), 1);
    }

    #[test]
    fn truncated_nested_closes() {
        let parsed = parse_streaming_json(r#"{"a":{"b":[1,2"#);
        assert!(parsed.contains_key("a"));
    }

    #[test]
    fn raw_newline_in_string_repairs() {
        let parsed = parse_streaming_json("{\"a\":\"x\ny\"}");
        assert_eq!(parsed["a"], "x\ny");
    }

    #[test]
    fn garbage_yields_empty_object() {
        assert!(parse_streaming_json("not json").is_empty());
    }

    #[test]
    fn whitespace_past_a_member_and_a_cut_escape_keep_the_call_readable() {
        let spaced = parse_streaming_json(r#"{"path":"a.rs",  "pat"#);
        assert_eq!(spaced.get("path"), Some(&Value::from("a.rs")));
        assert_eq!(spaced.len(), 1);
        let colon = parse_streaming_json(r#"{"path":"a.rs",  "patch": "#);
        assert_eq!(colon.get("patch"), Some(&Value::Null));
        let cut_escape = parse_streaming_json(r#"{"cmd":"a\"#);
        assert_eq!(cut_escape.get("cmd"), Some(&Value::from("a")));
    }
}
