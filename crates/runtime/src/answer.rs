use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};

use crate::session::{AnswerHandle, StatusLine};

const ANSWER_ECHO_BYTES: usize = 4096;
pub(crate) const HELD: &str = "The answer is held, not shown. Fix what this names, patch any draft below with `edit`, then call `answer` with only `summary`, or with a new `text`.";
pub(crate) const GUIDE: &str = "# answer\n\nThe last call of a turn: `summary` is the reply's first line, the status the user reads first, and `text` the rest. A summary alone is a whole reply.\n\nIt is checked before anyone sees it: open todos, numbers no tool printed, an open plan step. A refusal holds the draft and prints it as `[path#TAG]` rows: do the missing work, patch those rows with `edit`, and call `answer` with only `summary`. A correction edits the held draft. Do not resend the whole answer. An accepted or held call is a normal outcome, not a tool failure. Nothing after an accepted answer reaches the user.";

pub(crate) struct AnswerTool {
    handle: AnswerHandle,
    write: Option<Arc<dyn Tool>>,
}

pub(crate) fn tool(handle: AnswerHandle, tools: &[Arc<dyn Tool>]) -> Arc<dyn Tool> {
    let write = (tools.iter()).find(|tool| tool.name() == "write").cloned();
    handle.set_write(write.clone());
    Arc::new(AnswerTool { handle, write })
}

pub(crate) fn hold_file(
    write: Option<&Arc<dyn Tool>>,
    draft: &str,
    context: &ToolContext,
) -> Option<(PathBuf, String)> {
    let stem = (context.transcript.as_ref()).and_then(|path| path.file_stem());
    let stem = stem.map_or_else(|| "draft".into(), |stem| stem.to_string_lossy());
    let path = context.recovery_dir.as_ref()?.join("answers");
    std::fs::create_dir_all(&path).ok()?;
    let path = path.join(format!("{stem}.md"));
    let input = json!({"path": path.to_string_lossy(), "content": draft});
    let header = match write {
        Some(write) => {
            let output = write.execute(input.as_object()?.clone(), context);
            (!output.is_error).then_some(())?;
            yi_types::message::join_text(&output.result.content, "\n")
                .lines()
                .next()
                .map(str::to_owned)?
        }
        None => {
            std::fs::write(&path, draft).ok()?;
            format!("[{}]", path.display())
        }
    };
    let rows = yi_tools::hashline::format::format_numbered_lines(draft, 1);
    let all: Vec<&str> = rows.split('\n').collect();
    let mut used = 0usize;
    let kept = (all.iter())
        .take_while(|row| {
            used = used.saturating_add(row.len()).saturating_add(1);
            used <= ANSWER_ECHO_BYTES
        })
        .count();
    if kept == all.len() {
        return Some((path, format!("{header}\n{rows}")));
    }
    let next = format!("read {} offset {}", path.display(), kept.saturating_add(1));
    let (what, cap) = ("draft lines shown", "ANSWER_ECHO_BYTES");
    let row = crate::listed::cut_row(kept, all.len(), what, cap, ANSWER_ECHO_BYTES, &next);
    let mut shown: Vec<String> = std::iter::once(header)
        .chain(all.iter().take(kept).map(|row| (*row).to_owned()))
        .collect();
    shown.push(row);
    Some((path, shown.join("\n")))
}

fn outcome_output(text: impl Into<String>, outcome: &str) -> ToolOutput {
    let mut output = text_output(text);
    output.result.details = json!({"outcome": outcome});
    output
}

impl AnswerTool {
    /// Invariant: a reply on screen is kept as written or replaced by a new `text`; a status line
    /// under it is all a parent reads, and one over it prints the reply twice.
    fn stand(&self, line: &str, draft: &str) -> ToolOutput {
        let hidden = StatusLine::of(line).is_some_and(StatusLine::hides_a_standing_reply)
            && crate::session::headed(line, draft) != draft;
        let refusal = (hidden.then(|| "This status line would not be shown.".to_owned()))
            .or_else(|| self.handle.judge(draft));
        if let Some(refusal) = refusal {
            return outcome_output(format!("{refusal}\n{}", crate::session::FINISH), "held");
        }
        self.handle.stand();
        let mut output = outcome_output(
            "The reply above stands as the answer; the turn ends.",
            "accepted",
        );
        output.result.terminate = Some(true);
        output
    }
}

impl Tool for AnswerTool {
    fn name(&self) -> &str {
        "answer"
    }

    fn description(&self) -> &str {
        "End the turn, called alone and last: `summary` heads the reply, `text` the rest. Checked before it is shown; a refusal holds the draft for `edit`. Guide: read(\"yi://tools/answer\")."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "summary": {"type": "string"},
                "text": {"type": "string", "description": "markdown; omit to submit the held draft"}
            },
            "required": ["summary"]
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn rests_on_earlier(&self) -> bool {
        true
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        let summary = input.get("summary").and_then(Value::as_str);
        let line = summary.unwrap_or_default().trim();
        let given = input.get("text").and_then(Value::as_str).map(str::trim_end);
        let (draft, stands) = match (given.filter(|text| !text.is_empty()), self.handle.held()) {
            (Some(text), _) => (text.to_owned(), false),
            (None, Some(held)) => match held.submitted() {
                Some(text) => (text, false),
                None => {
                    let replace = !held.shown()
                        && StatusLine::of(line).is_some_and(StatusLine::hides_a_standing_reply);
                    (held.text, !replace)
                }
            },
            (None, None) if !line.is_empty() => (String::new(), false),
            (None, None) => return error_output("No draft is held: pass the answer as `text`."),
        };
        if stands {
            return self.stand(line, &draft);
        }
        let reply = crate::session::headed(line, &draft);
        let Some(refusal) = self.handle.judge(&reply) else {
            self.handle.accept(reply);
            return outcome_output("Answer delivered; the turn ends.", "accepted");
        };
        let held = hold_file(self.write.as_ref(), &draft, context);
        let view = held.as_ref().map_or("", |(_, view)| view.as_str());
        let shown = format!("{refusal}\n{HELD}\n{view}");
        self.handle.hold(draft, held.map(|(file, _)| file));
        outcome_output(shown.trim_end().to_owned(), "held")
    }
}
