//! the brief report: what a finished child's own calls say about the brief it was sent.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{BriefReport, LookedUp};

use super::ChildRecord;

pub(crate) const REPORT_ROWS: usize = 12;
pub(crate) const SHARED_MIN: u32 = 3;
const MISSING_CHARS: usize = 240;
const WHOLE: u32 = u32::MAX;
const CUT_ROW: &str = "[\u{2026} kept";
type Lines = (u32, u32);

pub(crate) type Looked = Mutex<HashMap<String, HashSet<String>>>;

/// A brief as its run opens: bytes, its own cut rows, when it was sent, and the index of the
/// child's first own message, after any fork seed and partition.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Brief {
    bytes: u64,
    cuts: u32,
    spawned_ms: u64,
    from: usize,
}

impl Brief {
    pub(crate) fn of(seeded: &[AgentMessage], task: &str) -> Self {
        let partition = seeded.last().filter(|message| {
            matches!(message.attribution(), yi_types::message::Attribution::Task)
        });
        let sent = partition.map(AgentMessage::plain_text).unwrap_or_default() + task;
        Self {
            bytes: u64::try_from(sent.len()).unwrap_or(u64::MAX),
            cuts: u32::try_from(sent.matches(CUT_ROW).count()).unwrap_or(u32::MAX),
            spawned_ms: yi_session::now_ms(),
            from: seeded.len(),
        }
    }
}

/// `lines` only where the call names them: a search or a piped read names none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lookup {
    pub(crate) path: String,
    pub(crate) lines: Option<Lines>,
}

fn clean(token: &str, root: &Path, under: &Path) -> Option<PathBuf> {
    let token = token.trim_matches(|ch| matches!(ch, '\'' | '"' | '`'));
    let path = Path::new(token);
    let joined = match path.strip_prefix(root) {
        Ok(inside) => inside.to_path_buf(),
        Err(_) if path.is_absolute() => return None,
        Err(_) => under.join(path),
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir if out.pop() => {}
            _ => return None,
        }
    }
    Some(out)
}

fn file(token: &str, root: &Path, under: &Path) -> Option<String> {
    let path = clean(token, root, under)?;
    (root.join(&path).is_file()).then(|| path.to_string_lossy().into_owned())
}

/// Programs whose file arguments are read; `sed -i`, a redirect target and a run script are not.
const READERS: [&str; 9] = ["cat", "sed", "grep", "rg", "awk", "nl", "bat", "jq", "tail"];

/// Incident: fifteen recorded children made 83 `bash` calls for every `read`, so a list built
/// from `read` alone was empty; four in ten of their shell reads were `sed -n A,Bp <file>`.
pub(crate) fn shell(command: &str, root: &Path) -> Vec<Lookup> {
    let mut out = Vec::new();
    let mut under = Some(PathBuf::new());
    for segment in yi_tools::command_segments(command, false) {
        let stages = yi_tools::command_segments(segment, true);
        // ponytail: words split at whitespace; a kept word must be a file that exists, so a
        // quoted space costs only a path that holds one.
        let mut words = stages
            .first()
            .copied()
            .unwrap_or_default()
            .split_whitespace();
        let alone = stages.len() == 1;
        let Some(program) = words.find(|word| !word.contains('=')) else {
            continue;
        };
        let program = program.trim_start_matches('(');
        let args: Vec<&str> = words
            .take_while(|word| {
                !word
                    .trim_start_matches(char::is_numeric)
                    .starts_with(['>', '<'])
            })
            .collect();
        if program == "cd" {
            under = args
                .first()
                .zip(under.as_deref())
                .and_then(|(dir, under)| clean(dir, root, under))
                .filter(|dir| root.join(dir).is_dir());
            continue;
        }
        let Some(under) = under.as_deref() else {
            continue;
        };
        if !READERS.contains(&program) || args.iter().any(|arg| arg.starts_with("-i")) {
            continue;
        }
        let lines = if alone { extent(program, &args) } else { None };
        // A search pattern or a sed script that spells a file's name is not a read of it.
        let scripted = usize::from(!matches!(program, "cat" | "nl" | "bat" | "tail"));
        out.extend(
            args.iter()
                .filter(|arg| !arg.starts_with('-'))
                .skip(scripted)
                .filter_map(|arg| file(arg, root, under))
                .map(|path| Lookup { path, lines }),
        );
    }
    out
}

fn extent(program: &str, args: &[&str]) -> Option<Lines> {
    match program {
        "cat" | "nl" | "bat" => Some((1, WHOLE)),
        "sed" if args.contains(&"-n") => args.iter().find_map(|arg| {
            let window = arg.trim_matches(|ch| matches!(ch, '\'' | '"'));
            let (from, to) = window.strip_suffix('p')?.split_once(',')?;
            Some((from.parse().ok()?, to.parse().ok()?))
        }),
        _ => None,
    }
}

fn line_number(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|line| u32::try_from(line).ok())
}

fn read_windows(args: &Map<String, Value>) -> Vec<Option<Lines>> {
    if args.contains_key("find") {
        return vec![None];
    }
    if let Some(Value::Array(ranges)) = args.get("ranges") {
        let pair = |range: &Value| {
            let from = line_number(range.get(0)?)?;
            Some((from, line_number(range.get(1)?)?))
        };
        return ranges.iter().map(pair).collect();
    }
    let from = args.get("offset").and_then(line_number).unwrap_or(1);
    let to = args
        .get("limit")
        .and_then(line_number)
        .map_or(WHOLE, |limit| from.saturating_add(limit).saturating_sub(1));
    vec![Some((from, to))]
}

pub(crate) fn lookups(tool: &str, args: &Map<String, Value>, root: &Path) -> Vec<Lookup> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let top = Path::new("");
    match tool {
        "bash" => text("command").map_or_else(Vec::new, |command| shell(command, root)),
        "grep" => text("path")
            .and_then(|path| file(path, root, top))
            .map(|path| Lookup { path, lines: None })
            .into_iter()
            .collect(),
        "read" => {
            let Some(path) = text("path").and_then(|path| file(path, root, top)) else {
                return Vec::new();
            };
            let window = |lines| Lookup {
                path: path.clone(),
                lines,
            };
            read_windows(args).into_iter().map(window).collect()
        }
        _ => Vec::new(),
    }
}

fn calls(message: &AgentMessage) -> impl Iterator<Item = (&str, &str, &Map<String, Value>)> {
    let content = match message {
        AgentMessage::Assistant { content, .. } => content.as_slice(),
        _ => &[],
    };
    content.iter().filter_map(|block| match block {
        Content::ToolCall {
            id,
            name,
            arguments,
            ..
        } => Some((id.as_str(), name.as_str(), arguments)),
        _ => None,
    })
}

#[derive(Default)]
pub(crate) struct Held {
    asked: HashMap<String, (String, Map<String, Value>, u64)>,
    seen_entries: HashSet<String>,
    lines: HashMap<String, Vec<(Lines, u64)>>,
}

impl Held {
    fn see(&mut self, entry: &str, message: &AgentMessage, root: &Path, before_ms: u64) {
        match message {
            _ if !self.seen_entries.insert(entry.to_owned()) => {}
            // Incident: a live session's tool result carries timestamp 0, so a real run marked
            // nothing; the request that made the call is what carries the time.
            AgentMessage::Assistant { timestamp, .. } if *timestamp <= before_ms => {
                for (id, name, args) in calls(message) {
                    self.asked
                        .insert(id.to_owned(), (name.to_owned(), args.clone(), *timestamp));
                }
            }
            AgentMessage::ToolResult {
                tool_call_id,
                content,
                is_error: false,
                ..
            } => {
                let Some((name, args, called_ms)) = self.asked.remove(tool_call_id.as_str()) else {
                    return;
                };
                let cut = content.iter().any(|block| {
                    matches!(block, Content::Text { text, .. } if text.contains("[\u{2026}"))
                });
                if cut {
                    return;
                }
                for lookup in lookups(&name, &args, root) {
                    let lines = lookup.lines.into_iter().map(|lines| (lines, called_ms));
                    self.lines.entry(lookup.path).or_default().extend(lines);
                }
            }
            _ => {}
        }
    }
}

fn unchanged_since(file: &Path, read_ms: u64) -> bool {
    let modified = std::fs::metadata(file)
        .and_then(|meta| meta.modified())
        .ok();
    modified
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|at| at.as_millis() <= u128::from(read_ms))
}

fn label((from, to): Lines) -> String {
    match to {
        WHOLE if from <= 1 => "whole".to_owned(),
        WHOLE => format!("L{from}-end"),
        _ => format!("L{from}-{to}"),
    }
}

/// The reader's `missing` words clamped to `MISSING_CHARS`, and the host's cut row apart from them.
fn missing_of(answer: &str, name: &str) -> Option<(String, String)> {
    let keyed = crate::schema::extract(answer)
        .ok()
        .and_then(|value| Some(value.get("missing")?.as_str()?.to_owned()));
    let lined = || {
        let line = answer
            .lines()
            .rev()
            .find_map(|line| line.trim().strip_prefix("Missing:"))?;
        Some(line.to_owned())
    };
    let said = keyed.or_else(lined)?;
    let (missing, missing_cut) =
        super::record::clamp_words(&said, MISSING_CHARS, "MISSING_CHARS", name);
    (!missing.is_empty()).then_some((missing, missing_cut))
}

pub(crate) type See<'a> = dyn FnMut(&str, &AgentMessage) + 'a;

pub(crate) struct Family<'a> {
    pub(crate) parent: &'a dyn Fn(u64, &mut See<'_>),
    pub(crate) parent_root: &'a Path,
    pub(crate) holds: &'a Mutex<Held>,
    pub(crate) looked: &'a Looked,
}

/// Invariant: a re-fetch is marked only where both sides name their lines, the parent's cover
/// the child's, and the file is as the parent read it.
pub(crate) fn build(
    name: &str,
    brief: Brief,
    messages: &[AgentMessage],
    root: &Path,
    family: &Family<'_>,
) -> BriefReport {
    let own = messages.get(brief.from..).unwrap_or_default();
    let mut result_bytes = 0usize;
    let mut found: BTreeMap<String, Vec<Lines>> = BTreeMap::new();
    for message in own {
        if let AgentMessage::ToolResult { content, .. } = message {
            let text = yi_types::message::join_text(content, "\n");
            result_bytes = result_bytes.saturating_add(text.len());
        }
        for (_, tool, args) in calls(message) {
            for lookup in lookups(tool, args, root) {
                found.entry(lookup.path).or_default().extend(lookup.lines);
            }
        }
    }
    let mut holds = family.holds.lock().ok();
    let wanted = found.values().any(|lines| !lines.is_empty());
    if let (true, Some(held), at) = (wanted, holds.as_mut(), brief.spawned_ms) {
        (family.parent)(at, &mut |id, seen| {
            held.see(id, seen, family.parent_root, at)
        });
    }
    // ponytail: a worktree child's copy is judged by the parent's file; compare content if a
    // worktree family shows a re-fetch marked on lines its own checkout had changed.
    let mut looked = family.looked.lock().ok();
    let mut rows: Vec<LookedUp> = found
        .into_iter()
        .map(|(path, lines)| {
            let had = holds.as_ref().and_then(|held| held.lines.get(&path));
            // Invariant: the record is shared by every child, and a child spawned earlier can
            // finish later, so a read made after this child's spawn was not held by it.
            let covers = |asked: &Lines| {
                had.into_iter().flatten().any(|((from, to), at)| {
                    *at <= brief.spawned_ms
                        && *from <= asked.0
                        && asked.1 <= *to
                        && unchanged_since(&family.parent_root.join(&path), *at)
                })
            };
            let held = lines.iter().find(|asked| covers(asked)).copied().map(label);
            let children = looked.as_mut().map_or(1, |looked| {
                let names = looked.entry(path.clone()).or_default();
                names.insert(name.to_owned());
                u32::try_from(names.len()).unwrap_or(u32::MAX)
            });
            LookedUp {
                path,
                held,
                children,
            }
        })
        .collect();
    rows.sort_by(|left, right| {
        (right.held.is_some(), right.children).cmp(&(left.held.is_some(), left.children))
    });
    let looked_up_total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    rows.truncate(REPORT_ROWS);
    let answer = super::answer_text(own);
    let (missing, missing_cut) = answer.and_then(|a| missing_of(&a, name)).unzip();
    BriefReport {
        brief_bytes: brief.bytes,
        result_bytes: u64::try_from(result_bytes).unwrap_or(u64::MAX),
        cut_rows: brief.cuts,
        looked_up_total,
        looked_up: rows,
        missing,
        missing_cut,
    }
}

pub(crate) fn render(report: &BriefReport, name: &str) -> String {
    let cuts = match report.cut_rows {
        0 => String::new(),
        1 => ", 1 cut row in it (it hit its size cap)".to_owned(),
        cuts => format!(", {cuts} cut rows in it (it hit its size cap)"),
    };
    let mut lines = vec![format!(
        "Its brief: {} bytes sent{cuts}; it pulled {} bytes of tool results.",
        report.brief_bytes, report.result_bytes
    )];
    if report.looked_up_total > 0 {
        let files = match report.looked_up_total {
            1 => "1 file".to_owned(),
            total => format!("{total} files"),
        };
        lines.push(format!("It looked up {files} itself:"));
    }
    for row in &report.looked_up {
        let held = row.held.as_ref().map(|l| format!("you already held {l}"));
        let shared = (row.children >= SHARED_MIN)
            .then(|| format!("{} of your children looked it up", row.children));
        let notes: Vec<String> = held.into_iter().chain(shared).collect();
        lines.push(match notes.is_empty() {
            true => format!("  {}", row.path),
            false => format!("  {}: {}", row.path, notes.join("; ")),
        });
    }
    let total = usize::try_from(report.looked_up_total).unwrap_or(usize::MAX);
    if report.looked_up.len() < total {
        let next = format!("read history://{name}");
        let (shown, what) = (report.looked_up.len(), "looked-up files");
        let row = crate::listed::cut_row(shown, total, what, "REPORT_ROWS", REPORT_ROWS, &next);
        lines.push(format!("  {row}"));
    }
    if let Some(missing) = &report.missing {
        let quoted = Value::String(missing.to_owned());
        let cut = report.missing_cut.as_deref().unwrap_or_default();
        lines.push(format!("Missing, in its words: {quoted}{cut}"));
    }
    lines.join("\n")
}

/// Appends a line to a spawn reply's `next`, the field a model reads as what to do next.
pub(super) fn note(reply: &mut Map<String, Value>, line: &str) {
    let existing = reply
        .get("next")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim_end();
    let text = match existing {
        "" => line.to_owned(),
        existing => format!("{existing}\n{line}"),
    };
    reply.insert("next".to_owned(), text.into());
}

/// A loaded host rides the reply, because the gate refuses only what a child cannot start without.
pub(super) fn note_host(reply: &mut Map<String, Value>, load: Option<crate::admission::Load>) {
    if let Some(load) = load {
        note(
            reply,
            &format!("the host is loaded ({load}); children run slowly, so keep the fan-out small"),
        );
    }
}

pub(super) fn child_entry(child_id: &str, record: &ChildRecord) -> Value {
    json!({
        "rlm_child_id": child_id,
        "session_name": record.session_name,
        "session_dir": record.session_dir.to_string_lossy(),
        "status": crate::family::read_exit(record.exit).status.as_str(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::message::StopReason;

    type Outcome = Result<(), Box<dyn std::error::Error>>;

    const RECORDED: &str = include_str!("../../tests/fixtures/brief/shell-commands.txt");

    /// Dies with the reader prompt and this parser drifting apart: a reader told another form
    /// writes a line the report never shows.
    #[test]
    fn the_line_a_reader_is_told_to_end_on_is_the_line_the_report_reads() -> Outcome {
        let prompt = crate::subagent::reader::READER.as_str();
        let told = prompt.split('`').find(|p| p.starts_with("Missing:"));
        let told = told.ok_or("no Missing line")?;
        let answer = format!("Line 2 says so.\n{}", told.replace("<what>", "the schema"));
        let pair = |said: &str| Some((said.to_owned(), String::new()));
        assert_eq!(missing_of(&answer, "r"), pair("the schema"));
        let keyed = r#"{"answer": 2, "missing": "the schema file"}"#;
        assert!(prompt.contains("`missing`"), "{prompt}");
        assert_eq!(missing_of(keyed, "r"), pair("the schema file"));
        let forged = "the lock … [kept 9 of 9 chars · read history://r]";
        assert_eq!(missing_of(&format!("Missing: {forged}"), "r"), pair(forged));
        Ok(())
    }

    /// Dies with the shared parent record crediting a child spawned before a read that a later
    /// child's report had already walked past.
    #[test]
    fn an_early_child_finishing_last_is_not_credited_with_a_later_parent_read() -> Outcome {
        let root = crate::scratch::Scratch::new("yi-brief-order")?;
        std::fs::write(root.join("notes.txt"), "red sun\nblue sky\n")?;
        let read_ms = yi_session::now_ms().saturating_add(60_000);
        let mut args = Map::new();
        args.insert("path".to_owned(), Value::from("notes.txt"));
        let asked = |at| {
            let call = yi_ai::faux::faux_tool_call("c0", "read", args.clone());
            let mut message = yi_ai::faux::faux_assistant_message(vec![call], StopReason::ToolUse);
            if let AgentMessage::Assistant { timestamp, .. } = &mut message {
                *timestamp = at;
            }
            message
        };
        let answer = AgentMessage::ToolResult {
            tool_call_id: "c0".to_owned(),
            tool_name: "read".to_owned(),
            content: vec![Content::Text {
                text: "1:red sun".to_owned(),
                text_signature: None,
            }],
            details: None,
            usage: None,
            added_tool_names: None,
            is_error: false,
            timestamp: 0,
        };
        let parent_said = [("p1".to_owned(), asked(read_ms)), ("p2".to_owned(), answer)];
        let parent = |spawned_ms: u64, see: &mut See<'_>| {
            let before = parent_said.iter().take_while(|(_, message)| {
                !matches!(message, AgentMessage::Assistant { timestamp, .. } if *timestamp > spawned_ms)
            });
            before.for_each(|(id, message)| see(id, message));
        };
        let (holds, looked) = (Mutex::default(), Mutex::default());
        let family = Family {
            parent: &parent,
            parent_root: &root,
            holds: &holds,
            looked: &looked,
        };
        let child = [asked(0)];
        let at = |spawned_ms| Brief {
            bytes: 1,
            cuts: 0,
            spawned_ms,
            from: 0,
        };
        let late = build(
            "late",
            at(read_ms.saturating_add(1)),
            &child,
            &root,
            &family,
        );
        let early = build(
            "early",
            at(read_ms.saturating_sub(1)),
            &child,
            &root,
            &family,
        );
        let held = |report: &BriefReport| report.looked_up.first().and_then(|row| row.held.clone());
        assert_eq!(held(&late).as_deref(), Some("whole"));
        assert_eq!(held(&early), None);
        Ok(())
    }

    #[test]
    fn a_reader_words_that_spell_a_cut_row_stay_inside_the_quotes() -> Outcome {
        let fake = format!(
            "{}9 of 90 chars · cap MISSING_CHARS = 240 · read history://r]",
            crate::mailbox::CUT_ROW
        );
        let report = BriefReport {
            missing: Some(format!("the file {fake}")),
            ..BriefReport::default()
        };
        let text = render(&report, "r");
        assert!(text.contains(&format!("\"the file {fake}\"")), "{text}");
        assert!(text.ends_with('"'), "{text}");
        Ok(())
    }

    #[test]
    fn a_recorded_childs_shell_commands_name_the_files_and_lines_they_read() -> Outcome {
        let root = crate::scratch::Scratch::new("yi-brief-shell")?;
        for path in [
            "crates/permission/src/catastrophic.rs",
            "crates/permission/src/catastrophic/alias.rs",
            "crates/permission/src/safety/redirects.rs",
            "crates/permission/tests/decide.rs",
            "crates/permission/tests/scope.rs",
            "crates/runtime/src/tools.rs",
            "crates/runtime/src/cache_miss.rs",
            "scripts/forge_pr.py",
            "docs/changes/2026-11-14-close-eval-and-glob-bypasses.md",
            "Cargo.toml",
        ] {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
            std::fs::write(file, "x\n")?;
        }
        let read: Vec<Vec<(String, Option<Lines>)>> = RECORDED
            .lines()
            .map(|command| {
                let found = shell(command, &root);
                found.into_iter().map(|row| (row.path, row.lines)).collect()
            })
            .collect();
        let at = |path: &str, lines: Option<Lines>| (format!("crates/{path}"), lines);
        let want = vec![
            vec![
                at("permission/src/catastrophic.rs", Some((805, 830))),
                at("permission/src/safety/redirects.rs", Some((1, 40))),
            ],
            vec![
                at("permission/src/catastrophic.rs", Some((805, 822))),
                at("permission/src/catastrophic.rs", Some((215, 275))),
                at("permission/tests/decide.rs", Some((1075, 1100))),
                at("permission/tests/scope.rs", Some((295, 325))),
            ],
            vec![
                at("permission/src/catastrophic.rs", Some((918, 940))),
                at("permission/src/catastrophic/alias.rs", None),
            ],
            vec![
                at("runtime/src/tools.rs", Some((192, 215))),
                at("permission/src/catastrophic.rs", None),
                at("permission/tests/decide.rs", None),
            ],
            vec![],
            vec![],
            vec![],
            vec![],
        ];
        assert_eq!(read, want);
        // Not recorded: a pattern with a bar in it, which a split at every bar read as a pipe.
        let quoted = shell("grep -n \"eval|glob\" Cargo.toml", &root);
        let found: Vec<&str> = quoted.iter().map(|row| row.path.as_str()).collect();
        assert_eq!(found, ["Cargo.toml"]);
        Ok(())
    }
}
