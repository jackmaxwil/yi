//! What an advisor is shown of the session that asks it, each part under a budget of its own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yi_tools::{Checkpoints, Tool, ToolContext, TreeId, cut_row};
use yi_types::message::{AgentMessage, Content, join_text};

use crate::commit::{holds_keys, redacted};
use crate::recap::{excerpt, exchanges};
use crate::rewrite::fenced_data;
use crate::subagent::SubagentHost;

const TYPED_CAP: usize = 16_384;
const WORK_CAP: usize = 16_384;
const CHANGES_CAP: usize = 16_384;
const CODE_CAP: usize = 12_000;
const TYPED_EACH: usize = 4_096;
/// A proposal is one long reply, and the reply is then the thing to judge.
const SAID_EACH: usize = 8_192;
const STEP_EACH: usize = 600;
const OTHER_FILES: usize = 40;
/// A slow tree costs the ask its diff, never the ask.
const CAPTURE: std::time::Duration = std::time::Duration::from_secs(10);
const WHOLE: &str = "read(\"history://parent/since/0\")";

pub(super) fn packet(
    host: &SubagentHost,
    question: Option<&str>,
    turns: usize,
    context: &ToolContext,
) -> Result<String, String> {
    let store = (host.options.store)().ok_or("this session keeps no transcript to show")?;
    let keyed = crate::title::keyed_messages(&store)?;
    let typed: Vec<&(String, AgentMessage)> = keyed.iter().filter(|(_, m)| is_typed(m)).collect();
    let latest = typed.last().map(|(_, message)| message.plain_text());
    let messages: Vec<&AgentMessage> = keyed.iter().map(|(_, message)| message).collect();
    let edited = edited(&messages, &context.cwd);
    let asked: Vec<String> = (typed.iter())
        .map(|(_, message)| note("Person", &message.plain_text(), TYPED_EACH))
        .collect();
    let mut parts = vec![
        part(
            "Everything the person typed, oldest first. This is the goal.",
            "typed messages",
            &newest(asked, TYPED_CAP, "typed messages", "TYPED_CAP"),
        ),
        part(
            &format!(
                "Yi's work over the last {turns} typed turns. Its own words are claims, not findings."
            ),
            "latest work",
            &work(&messages, turns),
        ),
    ];
    let from = typed.len().saturating_sub(turns.max(1));
    let opened: Vec<&str> = (typed.iter().take(from.saturating_add(1)).rev())
        .map(|(id, _)| id.as_str())
        .collect();
    let changes = changes(&store, host, &opened, &edited, context);
    // With no edit in it to judge, the plan is the latest work.
    let planned = !matches!(&changes, Ok(Some(Changes { edits: true, .. })));
    parts.push(match changes {
        Ok(Some(Changes { head, text, .. })) => part(head, "changes", &text),
        Ok(None) => "No file changed.".to_owned(),
        Err(why) => format!(
            "[… the changes are not shown: {why}; read(\"<path>\") shows a file as it stands]"
        ),
    });
    if planned {
        let plan = open_plan(host);
        parts.extend(plan.map(|text| part("The plan Yi has open.", "open plan", &text)));
    }
    if let Some(task) = question.map(str::to_owned).or(latest) {
        parts.push(match code(&task, &edited, context) {
            Ok(text) => part("A map of the code the question touches.", "code map", &text),
            Err(why) => format!(
                "[… no map of the code: {}; grep finds what the question names]",
                clip(why.trim(), STEP_EACH)
            ),
        });
    }
    clean(&parts.join("\n\n"))
}

pub(super) fn clean(text: &str) -> Result<String, String> {
    let mut redactor =
        yi_tools::Redactor::new().ok_or("what hides keys from another model could not build")?;
    let mut out = Vec::new();
    redactor.push(text.as_bytes(), &mut out);
    redactor.finish(&mut out);
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The same before a cut, which can leave half a key that no shape matches. Empty when Yi cannot
/// tell them: [`packet`] then sends nothing.
pub(super) fn bare(text: &str) -> String {
    clean(text).unwrap_or_default()
}

fn part(head: &str, label: &str, text: &str) -> String {
    format!("{head}\n{}", fenced_data(label, text))
}

fn is_typed(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::User { attribution, timestamp, .. } if attribution.reads_as_typed(*timestamp))
}

fn note(who: &str, text: &str, cap: usize) -> String {
    let why = format!("the advisor's per-message cap is {cap}; {WHOLE}");
    format!("{who}: {}", excerpt(bare(text).trim(), cap, &why))
}

/// The newest parts that fit, oldest first, opening on a row that names what was left out.
fn newest(parts: Vec<String>, cap: usize, what: &str, name: &str) -> String {
    let total = parts.len();
    let mut kept = Vec::new();
    let mut used = 0_usize;
    for part in parts.into_iter().rev() {
        used = used.saturating_add(part.chars().count()).saturating_add(1);
        if used > cap && !kept.is_empty() {
            break;
        }
        kept.push(part);
    }
    if kept.is_empty() {
        return "(none)".to_owned();
    }
    if kept.len() < total {
        kept.push(cut_row(kept.len(), total, what, name, cap, WHOLE));
    }
    kept.reverse();
    kept.join("\n")
}

fn work(messages: &[&AgentMessage], turns: usize) -> String {
    let exchanges = exchanges(messages.iter().copied());
    let from = exchanges.len().saturating_sub(turns.max(1));
    let mut lines = Vec::new();
    for exchange in exchanges.iter().skip(from) {
        if !exchange.asked.is_empty() {
            let asked = clip(&exchange.asked, 200);
            lines.push(format!("-- the person asked: {asked}"));
        }
        for message in &exchange.span {
            step(message, &mut lines);
        }
    }
    newest(lines, WORK_CAP, "steps", "WORK_CAP")
}

fn step(message: &AgentMessage, lines: &mut Vec<String>) {
    match message {
        AgentMessage::Assistant { content, .. } => {
            let said = join_text(content, "\n");
            if !said.trim().is_empty() {
                lines.push(note("Yi said", &said, SAID_EACH));
            }
            for block in content {
                match block {
                    Content::ToolCall {
                        name, arguments, ..
                    } if name != super::NAME => {
                        lines.push(format!("[{name}] {}", did(name, arguments)));
                    }
                    _ => {}
                }
            }
        }
        AgentMessage::ToolResult {
            tool_name,
            is_error,
            content,
            details,
            ..
        } => {
            let code = (details.as_ref())
                .and_then(|details| details.get("exitCode")?.as_i64())
                .filter(|code| *code != 0);
            let said = || excerpt(bare(&join_text(content, "\n")).trim(), STEP_EACH, STEP_CUT);
            match code {
                Some(code) => lines.push(format!("  exit {code}: {}", said())),
                None if *is_error => lines.push(format!("  {tool_name} failed: {}", said())),
                None => {}
            }
        }
        AgentMessage::BashExecution {
            command, exit_code, ..
        } => lines.push(format!(
            "[the person ran] {} (exit {})",
            clip(command, STEP_EACH),
            exit_code.unwrap_or_default()
        )),
        _ => {}
    }
}

const STEP_CUT: &str = "the advisor's cap on one result is 600; read(\"history://parent/since/0\")";

fn did(name: &str, arguments: &Map<String, Value>) -> String {
    let paths = yi_context::details::call_paths(name, arguments);
    if !paths.is_empty() {
        return paths.join(", ");
    }
    let first = arguments.values().find_map(Value::as_str);
    clip(first.unwrap_or_default().trim(), STEP_EACH)
}

fn clip(text: &str, cap: usize) -> String {
    let text = bare(text);
    let total = text.chars().count();
    if total <= cap {
        return text;
    }
    let kept: String = text.chars().take(cap).collect();
    format!("{kept} [… {cap} of {total} characters; {WHOLE}]")
}

/// The files this session's own calls wrote, as the project's tree spells them.
fn edited(messages: &[&AgentMessage], cwd: &Path) -> BTreeSet<String> {
    let mut ops = yi_context::FileOps::default();
    for message in messages {
        yi_context::details::extract_file_ops_from_message(message, &mut ops);
    }
    (ops.edited.into_iter().chain(ops.written))
        .map(|path| match Path::new(&path).strip_prefix(cwd) {
            Ok(inside) => inside.to_string_lossy().into_owned(),
            Err(_) => path.trim_start_matches("./").to_owned(),
        })
        .collect()
}

struct Changes {
    head: &'static str,
    text: String,
    /// Whether the work shown made any of it itself.
    edits: bool,
}

/// The diff since the oldest shown turn began; when the session edited nothing since, the diff
/// since it began. `None` when nothing changed, an error when nothing could be compared.
fn changes(
    store: &yi_session::SharedSession,
    host: &SubagentHost,
    opened: &[&str],
    edited: &BTreeSet<String>,
    context: &ToolContext,
) -> Result<Option<Changes>, String> {
    let turns = crate::checkpoint::turns(store);
    let shown = (opened.iter()).find_map(|id| turns.iter().find(|turn| turn.entry_id == **id));
    let root = crate::checkpoint::checkpoint_root(&host.options.home);
    let said = |error: &dyn std::fmt::Display| error.to_string();
    let Some(first) = turns.first() else {
        return Err("no snapshot was taken before this work".to_owned());
    };
    let shadow = Checkpoints::open(&root, &context.cwd).map_err(|error| said(&error))?;
    let shadow = shadow.own_index();
    let now = (shadow.capture_within(CAPTURE)).map_err(|error| said(&error))?;
    let since = |turn: &crate::checkpoint::Turn| -> Result<_, String> {
        let diff = shadow.diff(&TreeId::new(&turn.start.tree), &now);
        let diff = diff.map_err(|error| said(&error))?;
        let plans = &host.options.plans_dir;
        let diff = redacted(diff.as_str().as_bytes()).unwrap_or_default();
        Ok(shown_diff(&diff, edited, plans, context))
    };
    if let Some((text, true)) = shown.map(since).transpose()?.flatten() {
        let (head, edits) = ("What changed in the files since that work began.", true);
        return Ok(Some(Changes { head, text, edits }));
    }
    Ok(since(first)?.map(|(text, _)| Changes {
        head: "Yi edited no file in that work. What changed since the session began.",
        text,
        edits: false,
    }))
}

fn shown_diff(
    diff: &str,
    edited: &BTreeSet<String>,
    plans: &Path,
    context: &ToolContext,
) -> Option<(String, bool)> {
    let files = diff.split("\ndiff --git ").filter(|file| !file.is_empty());
    let named = files.map(|file| {
        let file = file.trim_start_matches("diff --git ");
        let head = file.lines().next().unwrap_or_default();
        let name = head.rsplit_once(" b/").map_or(head, |(_, name)| name);
        (name.to_owned(), file)
    });
    let under = |roots: &[PathBuf], name: &str| yi_tools::walled(roots, &context.cwd.join(name));
    // A moved file's header names where it was, which can be behind the wall it came out of.
    let from = |file: &str| -> Option<String> {
        let mut head = file.lines().take_while(|line| !line.starts_with("@@"));
        head.find_map(|line| line.strip_prefix("rename from ").map(str::to_owned))
    };
    let seen = |name: &str, file: &str| {
        !under(&context.deny_read, name)
            && !from(file).is_some_and(|from| under(&context.deny_read, &from))
    };
    let plans = [plans.to_path_buf()];
    let (own, others): (Vec<_>, Vec<_>) = named
        .filter(|(name, file)| seen(name, file) && !under(&plans, name))
        .partition(|(name, _)| edited.contains(name));
    let mut out: Vec<String> = Vec::new();
    // Each file gets an even share, so a long first file never hides the rest.
    let share = CHANGES_CAP / own.len().max(1);
    for (name, file) in &own {
        if holds_keys(name) || from(file).is_some_and(|from| holds_keys(&from)) {
            out.push(format!(
                "[… {name} changed; its text is not shown, since keys are kept in it]"
            ));
            continue;
        }
        let next = format!("read(\"{name}\")");
        out.push(yi_context::fit(file, yi_context::Bytes(share), &next).text);
    }
    if !others.is_empty() {
        let names: Vec<&str> = (others.iter().take(OTHER_FILES))
            .map(|(name, _)| name.as_str())
            .collect();
        out.push(format!(
            "Also changed since then, by a command, a subagent, the person or another session: {}",
            names.join(", ")
        ));
        if others.len() > OTHER_FILES {
            let next = "grep the project for what the question names";
            let total = others.len();
            out.push(cut_row(
                OTHER_FILES,
                total,
                "other files",
                "OTHER_FILES",
                OTHER_FILES,
                next,
            ));
        }
    }
    (!out.is_empty()).then(|| (out.join("\n"), !own.is_empty()))
}

fn open_plan(host: &SubagentHost) -> Option<String> {
    let plan = crate::plan::canonical_plan(&host.options.store, &host.options.plans_dir).ok()?;
    let url = format!("plan://{}", plan.id);
    let text = host.resolver()?.fetch(&url.parse().ok()?).ok()?.text;
    let next = format!("read(\"{url}\")");
    Some(yi_context::fit(&bare(&text), yi_context::Bytes(CHANGES_CAP), &next).text)
}

fn code(task: &str, edited: &BTreeSet<String>, context: &ToolContext) -> Result<String, String> {
    let input = json!({"task": task, "paths": edited, "budget": CODE_CAP});
    let input = input.as_object().cloned().unwrap_or_default();
    let output = yi_tools::GetContextTool.execute(input, context);
    let text = join_text(&output.result.content, "\n");
    match output.is_error {
        true => Err(text),
        false => Ok(text),
    }
}
