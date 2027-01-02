use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};

use crate::session::{AnswerHandle, Draft, StatusLine};

const ANSWER_ECHO_BYTES: usize = 4096;
pub(crate) const HELD: &str = "The answer is held, not shown. Fix what this names, then call `answer` with `summary` and a `patch` of the draft rows below, with only `summary`, or with a new `text`.";
pub(crate) const GUIDE: &str = "# answer\n\nThe last call of a turn: `summary` is the reply's first line, the status the user reads first, and `text` the rest. A summary alone is a whole reply.\n\nIt is checked before anyone sees it: open todos, numbers no tool printed, an open plan step. A refusal holds the draft and prints its numbered rows: do the missing work, then call `answer` with `summary` and a `patch` of those rows, in the line edits `edit` takes (`PUT 2.=2:` then `+the new row`), or with only `summary` to submit it as it is. Do not resend the whole answer. An accepted or held call is a normal outcome, not a tool failure. Nothing after an accepted answer reaches the user.\n\nWhen a job or a watcher returns after the answer, the answer is held the same way: patch the rows it made wrong, or pass only `summary` to end the turn silently.";

struct AnswerTool {
    handle: AnswerHandle,
}

pub(crate) type HandleFn = dyn Fn() -> Option<AnswerHandle> + Send + Sync;

/// The tool as its session holds it, so it holds the session by name alone.
struct AnswerCall(Arc<HandleFn>);

pub(crate) fn tool(handle: Arc<HandleFn>) -> Arc<dyn Tool> {
    Arc::new(AnswerCall(handle))
}

/// The draft's numbered rows, and past the cap the file that has them all. Incident: `write` and
/// `edit` refuse a path in the session store, so in 106 held answers no draft was ever a file.
pub(crate) fn hold_file(draft: &str, dir: &Path, transcript: Option<&Path>) -> Option<String> {
    let stem = transcript.and_then(Path::file_stem);
    let stem = stem.map_or_else(|| "draft".into(), |stem| stem.to_string_lossy());
    let path = dir.join("answers");
    std::fs::create_dir_all(&path).ok()?;
    let path = path.join(format!("{stem}.md"));
    std::fs::write(&path, draft).ok()?;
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
        return Some(rows);
    }
    let next = format!("read {} offset {}", path.display(), kept.saturating_add(1));
    let (what, cap) = ("draft lines shown", "ANSWER_ECHO_BYTES");
    let row = crate::listed::cut_row(kept, all.len(), what, cap, ANSWER_ECHO_BYTES, &next);
    let mut shown: Vec<&str> = all.into_iter().take(kept).collect();
    shown.push(&row);
    Some(shown.join("\n"))
}

/// The line edits an `answer` call carries, None for a blank one.
pub(crate) fn patch_of(input: &Map<String, Value>) -> Option<&str> {
    let patch = input.get("patch").and_then(Value::as_str)?;
    (!patch.trim().is_empty()).then_some(patch)
}

fn outcome_output(text: impl Into<String>, outcome: &str) -> ToolOutput {
    let mut output = text_output(text);
    output.result.details = json!({"outcome": outcome});
    output
}

impl AnswerTool {
    /// Invariant: the delivered answer changes by `patch` alone, so a `text` over it is refused,
    /// and so is a Problem or Ready line, news no one would see. A refused call changes no row.
    fn edit(&self, line: &str, rewrites: bool, held: Draft) -> ToolOutput {
        let patched = held.submitted();
        let unseen = StatusLine::of(line).is_some_and(StatusLine::hides_a_standing_reply)
            && crate::session::headed(line, &held.text) != held.text;
        let refusal = match rewrites || unseen {
            true => Some("These words would not be shown.".to_owned()),
            // The answer was judged when it was delivered; open work can still hold a silent end.
            false => (self.handle).judge(patched.as_deref().unwrap_or("The answer stands.")),
        };
        if let Some(refusal) = refusal {
            let unmade = patched.map_or("", |_| " The patch was not made.");
            let rows = self.handle.held().map_or(held.text, |draft| draft.text);
            let choices = self.handle.edit_or_leave(&rows);
            return outcome_output(format!("{refusal}{unmade}\n{choices}"), "held");
        }
        let said = match patched {
            Some(text) => {
                self.handle.accept_edit(text);
                "The edited answer takes the delivered one's place; the turn ends."
            }
            None => {
                self.handle.stand();
                "The delivered answer stands; the turn ends silently."
            }
        };
        let mut output = outcome_output(said, "accepted");
        output.result.terminate = Some(true);
        output
    }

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

impl Tool for AnswerCall {
    fn name(&self) -> &str {
        "answer"
    }

    fn description(&self) -> &str {
        "End the turn, called alone and last: `summary` heads the reply, `text` the rest. Checked before it is shown; a refusal holds the draft for `patch`. Guide: read(\"yi://tools/answer\")."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "summary": {"type": "string"},
                "text": {"type": "string", "description": "markdown; omit to submit the held draft"},
                "patch": {"type": "string", "description": "line edits to the held draft, as `edit` takes them"}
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
        let Some(handle) = (self.0)() else {
            return error_output("The session has closed.");
        };
        let this = AnswerTool { handle };
        let summary = input.get("summary").and_then(Value::as_str);
        let line = summary.unwrap_or_default().trim();
        let given = input.get("text").and_then(Value::as_str).map(str::trim_end);
        let given = given.filter(|text| !text.is_empty());
        let mut held = this.handle.held();
        if let Some(patch) = patch_of(&input) {
            let patched = match held {
                Some(held) if given.is_none() => held.patched(patch),
                Some(_) => Err("Pass `patch` or a new `text`, not both.".to_owned()),
                None => Err("No draft is held: pass the answer as `text`.".to_owned()),
            };
            held = match patched {
                Ok(draft) => Some(draft),
                Err(refusal) => return error_output(refusal),
            };
        }
        if let Some(held) = held.take_if(|held| held.delivered()) {
            return this.edit(line, given.is_some(), held);
        }
        let (draft, stands) = match (given, held) {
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
            return this.stand(line, &draft);
        }
        let reply = crate::session::headed(line, &draft);
        let Some(refusal) = this.handle.judge(&reply) else {
            this.handle.accept(reply);
            return outcome_output("Answer delivered; the turn ends.", "accepted");
        };
        let dir = context.recovery_dir.as_deref();
        let view = dir.and_then(|dir| hold_file(&draft, dir, context.transcript.as_deref()));
        let shown = format!("{refusal}\n{HELD}\n{}", view.unwrap_or_default());
        this.handle.hold(draft);
        outcome_output(shown.trim_end().to_owned(), "held")
    }
}
