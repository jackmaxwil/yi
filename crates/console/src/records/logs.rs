//! What a session ran and printed, then the tail of the log its worker writes on the host.

use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Content};

use super::trace::target;
use super::{Row, Tone, clean, kept};

/// Tool calls listed, newest last; older ones are not lines of this list.
const CALLS: usize = 40;
/// Lines of one call's output an opened row shows.
const PRINTED: usize = 20;

/// Unix milliseconds as `HH:MM:SS.mmm` in UTC, the clock the worker's own lines use.
fn clock(at: u64) -> String {
    let day = at % 86_400_000;
    let (h, m, s, ms) = (
        day / 3_600_000,
        day / 60_000 % 60,
        day / 1_000 % 60,
        day % 1_000,
    );
    format!("{h:02}:{m:02}:{s:02}.{ms:03}")
}

pub(crate) fn rows(entries: &[&Entry], log: Option<&Result<String, String>>) -> Vec<Row> {
    // Only the replies that hold the listed calls are read: the older ones are counted.
    let (mut total, mut from) = (0_usize, 0);
    for (at, entry) in entries.iter().enumerate().rev() {
        let Entry::Message {
            message: AgentMessage::Assistant { content, .. },
            ..
        } = entry
        else {
            continue;
        };
        let made = content
            .iter()
            .filter(|block| matches!(block, Content::ToolCall { .. }));
        if total < CALLS {
            from = at;
        }
        total = total.saturating_add(made.count());
    }
    let mut calls: Vec<Call> = Vec::new();
    for entry in entries.iter().skip(from) {
        let Entry::Message { id, message, .. } = entry else {
            continue;
        };
        match message {
            AgentMessage::Assistant { content, .. } => {
                for (block, content) in content.iter().enumerate() {
                    if let Content::ToolCall {
                        id: call,
                        name,
                        arguments,
                        ..
                    } = content
                    {
                        let said = target(arguments).map_or("", |(_, said)| said);
                        calls.push(Call {
                            id: format!("call/{id}/{block}"),
                            call,
                            at: entry.timestamp(),
                            name,
                            text: clean(format!("{name} {said}").trim_end()),
                            result: None,
                        });
                    }
                }
            }
            AgentMessage::ToolResult {
                tool_call_id,
                is_error,
                ..
            } => {
                // Invariant: ids repeat across replies on some providers; the last open call takes it.
                let open = |call: &&mut Call| call.result.is_none() && call.call == tool_call_id;
                if let Some(call) = calls.iter_mut().rev().find(open) {
                    call.result = Some((*is_error, message));
                }
            }
            _ => {}
        }
    }
    let skip = calls.len().saturating_sub(CALLS);
    let mut rows = Vec::new();
    if total > CALLS {
        rows.push(Row::cut(
            "cut/calls",
            format!(
                "[…] {CALLS} of {total} tool calls listed (CALLS {CALLS}); scroll the chat up for the older ones"
            ),
        ));
    }
    rows.extend(calls.into_iter().skip(skip).map(Call::row));
    match log {
        None => rows.push(Row::cut(
            "log/asked",
            "reading the worker's log…".to_owned(),
        )),
        Some(Err(why)) => rows.push(Row {
            tone: Tone::Bad,
            ..Row::cut(
                "log/refused",
                format!("the worker's log was not read: {}", clean(why)),
            )
        }),
        Some(Ok(text)) => rows.extend(text.lines().enumerate().filter_map(worker)),
    }
    rows
}

struct Call<'a> {
    id: String,
    call: &'a str,
    at: u64,
    name: &'a str,
    text: String,
    /// Whether it failed, and the message that says what it printed, read only for a listed call.
    result: Option<(bool, &'a AgentMessage)>,
}

impl Call<'_> {
    fn row(self) -> Row {
        let (failed, printed) = (self.result).map_or((false, String::new()), |(failed, said)| {
            (failed, said.plain_text())
        });
        let more = printed_rows(&printed, self.name);
        let level = if failed { "WARN" } else { "INFO" };
        let lead = format!("{} {level}", clock(self.at));
        let waiting = if self.result.is_none() {
            "no result yet"
        } else {
            ""
        };
        Row {
            id: self.id,
            depth: 0,
            lead,
            text: self.text,
            tail: waiting.to_owned(),
            tone: if failed { Tone::Warn } else { Tone::Plain },
            more,
            ..Row::default()
        }
    }
}

fn printed_rows(printed: &str, name: &str) -> Vec<String> {
    let name = clean(name);
    let lines = || printed.lines().filter(|line| !line.trim().is_empty());
    let total = lines().count();
    let mut more: Vec<String> = lines().take(PRINTED).map(clean).collect();
    if total > PRINTED {
        more.push(format!(
            "[…] {PRINTED} of {total} output lines of {name} shown (PRINTED {PRINTED}); open its card in the chat for the rest"
        ));
    }
    more
}

/// One line of the log as the host served it; its first line and any cut row name themselves.
fn worker((at, raw): (usize, &str)) -> Option<Row> {
    let text = kept(raw, "~/.yi/daemon.worker.log on the host has the rest");
    if text.trim().is_empty() {
        return None;
    }
    let id = format!("log/{at}");
    if at == 0 || text.starts_with("[…") {
        return Some(Row::cut(&id, text));
    }
    let said = text.to_ascii_lowercase();
    let named =
        |word: &str| said.starts_with(word) || said.contains(&format!("\"level\":\"{word}"));
    let (lead, tone) = if named("error") || said.contains("panicked at") {
        ("ERROR", Tone::Bad)
    } else if named("warn") {
        ("WARN", Tone::Warn)
    } else {
        ("INFO", Tone::Plain)
    };
    Some(Row {
        id,
        lead: format!("worker {lead}"),
        tone,
        more: vec![text.clone()],
        text,
        ..Row::default()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    type Check = Result<(), Box<dyn std::error::Error>>;

    /// `count` replies, each a call and its result; every call id is `c0`, as a provider that counts
    /// from zero sends them.
    fn ran(count: usize, printed: &str) -> Result<Vec<Entry>, serde_json::Error> {
        let one = |at: usize| {
            let usage = yi_types::message::Usage::zero();
            [
                json!({"type": "message", "id": format!("a{at}"), "parentId": null, "seq": 0,
                    "timestamp": at, "message": {"role": "assistant", "content": [{"type": "toolCall",
                    "id": "c0", "name": "bash", "arguments": {"command": format!("run {at}")}}],
                    "api": "a", "provider": "p", "model": "m", "usage": usage,
                    "stopReason": "toolUse", "timestamp": 0}}),
                json!({"type": "message", "id": format!("r{at}"), "parentId": null, "seq": 0,
                    "timestamp": at, "message": {"role": "toolResult", "toolCallId": "c0",
                    "toolName": "bash", "content": [{"type": "text", "text":
                    format!("{at}\n{printed}")}], "isError": false, "timestamp": 0}}),
            ]
        };
        let entries = (0..count).flat_map(one);
        entries.map(serde_json::from_value).collect()
    }

    fn listed(entries: &[Entry]) -> Vec<Row> {
        let entries: Vec<&Entry> = entries.iter().collect();
        rows(&entries, Some(&Ok(String::new())))
    }

    fn traced(entries: &[&Entry]) -> Vec<Row> {
        let (mut trace, mut rows) = (super::super::Trace::default(), Vec::new());
        trace.read(&mut rows, entries, super::super::SLICE);
        rows
    }

    #[test]
    fn older_calls_and_longer_output_are_cut_by_name_and_only_past_the_cap() -> Check {
        let whole = listed(&ran(CALLS, &"x\n".repeat(PRINTED - 1))?);
        assert_eq!(whole.len(), CALLS);
        let last = whole.last().ok_or("a call")?;
        assert_eq!(
            (last.text.as_str(), last.more.len()),
            ("bash run 39", PRINTED)
        );
        assert_eq!(last.more.first().map(String::as_str), Some("39"));

        let cut = listed(&ran(CALLS + 1, &"x\n".repeat(PRINTED))?);
        let head = cut.first().ok_or("a cut row")?;
        assert_eq!(
            head.text,
            "[…] 40 of 41 tool calls listed (CALLS 40); scroll the chat up for the older ones"
        );
        assert_eq!((head.cut, cut.len()), (true, CALLS + 1));
        assert_eq!(
            cut.last()
                .and_then(|row| row.more.last())
                .map(String::as_str),
            Some(
                "[…] 20 of 21 output lines of bash shown (PRINTED 20); open its card in the chat for the rest"
            )
        );
        Ok(())
    }

    #[test]
    fn a_long_line_is_cut_on_a_character_and_says_how_much() {
        let long = "é".repeat(2_001);
        assert_eq!(clean(&"é".repeat(2_000)).chars().count(), 2_000);
        assert!(
            clean(&long).ends_with(
                "é […] 2000 of 2001 characters (LINE_CHARS 2000); the chat has the rest"
            ),
            "{}",
            clean(&long)
        );
        let rows = rows(&[], Some(&Ok(format!("head\n{long}"))));
        let line = rows.last().map(|row| row.text.as_str()).unwrap_or_default();
        assert!(
            line.ends_with("; ~/.yi/daemon.worker.log on the host has the rest"),
            "{line}"
        );
        assert_eq!(clean("\u{1b}[31mred\tink"), "[31mred ink");
    }

    /// Dies with a tool or a model named to turn the rest of its row round, or to hide in it.
    #[test]
    fn no_row_carries_a_character_that_hides_or_turns_text() -> Check {
        let mut entries = Vec::new();
        for entry in ran(1, "ou\u{2066}t\n")? {
            let text = serde_json::to_string(&entry)?;
            let text = text
                .replace("bash", "ba\u{202e}sh")
                .replace("\"m\"", "\"m\u{200b}o\"");
            entries.push(serde_json::from_str::<Entry>(&text)?);
        }
        let asked = json!({"type": "message", "id": "u", "parentId": null, "seq": 0, "timestamp": 0,
            "message": {"role": "user", "content": "go", "attribution": "user", "timestamp": 0}});
        entries.insert(0, serde_json::from_value(asked)?);
        let entries: Vec<&Entry> = entries.iter().collect();
        let rows = [
            rows(&entries, Some(&Ok("head\nlo\u{202e}g".to_owned()))),
            traced(&entries),
        ];
        let drawn = format!(
            "{:?}",
            rows.map(|rows| rows
                .into_iter()
                .flat_map(|row| [vec![row.text], row.more].concat())
                .collect::<Vec<_>>()
                .join("\n"))
        );
        for name in [
            "tool: bash",
            "model: mo",
            "decided: bash",
            "bash run 0",
            "out",
            "log",
        ] {
            assert!(drawn.contains(name), "{name}\n{drawn}");
        }
        assert!(!drawn.contains("\\u{"), "{drawn}");
        Ok(())
    }
}
