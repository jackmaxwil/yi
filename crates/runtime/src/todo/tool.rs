use std::borrow::Cow;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output_kind, text_output};
use yi_types::plan::doc::{BlockedOn, TODO_LABEL_MAX, Todo, TodoLabel, TodoStateName};
use yi_types::todo::{PhaseName, TodoId};

use super::{Op, Target, TodoError, TodoStore, mirror, text};

pub const NAME: &str = "todo";

pub const DESCRIPTION: &str = "Your task list; the user sees every change live. Set it before the first changing call with a checklist (`## Phase`, `- [ ] label`, `[>]` running, `[x]` done, `[-]` dropped, `[!]` blocked). While an item is open, every bash, edit, write and ipython call names its item, todo=\"t2\", and the call that finishes it says \"t2 done\" (ticked on success; naming a later item closes the one before). This tool moves the rest: start, block, unblock, drop, append, rm, view, and `done` with evidence when no call proves an item. While a plan is open the plan is the list. Full guide: read(\"yi://tools/todo\").";

pub const GUIDE: &str = "Task list; the user sees changes. Before multi-step work, `init` phases or `set` a checklist (`## Phase`, `- [ ] label`; states `[>]` running, `[x]` done, `[-]` dropped, `[!]` blocked; two spaces nest). An open plan owns its todos; these ops move only your items. After the list exists, every bash, edit, write and ipython call names the item it works on in its own `todo` argument (`t2`), and the call that finishes the item says `t2 done`: the item is ticked when that call succeeds, with the call as its evidence, and a call that fails or becomes a background job ticks nothing. Naming a later item starts it and closes the one before on its last successful call. `answer` closes the running item only with a held proof, as the only open item, check green or absent, and not under Problem: or Ready:. A work call with no `todo` counts toward the running item and does not finish it, and its result says so; the environment block's `todos:` line names the running item and the open ids. `set` keeps the id of every label it keeps. Ops for the rest: `start` (pending→running, one at a time), `done` with evidence when no call proves the item, `block` on user|external|child or an address with an unblock note, `unblock`, `drop` with a reason, `append` (optionally under a parent), `rm`, `view`. Reminders block on `clock://at <ISO time>`, `clock://in 30m` or `file://<path>` and survive restarts. Repeat with `await rlm.subscribe(\"clock://<cron>\", create={\"label\": ...})` in ipython, never a system scheduler this session cannot see or stop. Labels are verbatim and unique. Batch todo calls with real work. Results end with next: lines to copy. `start check=` sets a row's check once; `done` runs it, closing only on exit 0 with the command as evidence, else leaving the row running with output. No call replaces or blanks it; only `drop` with a reason bypasses a red. After edits the runtime appends a drive row; its `done` needs a quoted line a tool printed and a picture read this request, or `no picture: <surface>` (how: read(\"yi://skills/verify\")).";

const OPS: [&str; 10] = [
    "set", "init", "append", "start", "done", "drop", "block", "unblock", "rm", "view",
];

/// Rides a block on the user that carries no options: the moment a fault of Yi's own is about
/// to be handed over as a chore.
pub(crate) const OWN_FAULT_HINT: &str = "if what stopped you is Yi's own behaviour (a refusal, limit, kill or crash from Yi's tools that the task does not explain), read(\"yi://skills/unblock\") before you ask";

pub(crate) fn wants_own_fault_hint(on: &BlockedOn, has_ask: bool) -> bool {
    matches!(on, BlockedOn::User) && !has_ask
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "required": ["op"],
        "properties": {
            "op": {"type": "string", "enum": OPS, "description": "required: the move; done/drop/rm also take a phase, or nothing for all"},
            "list": {"type": "string", "description": "set: the checklist; trailing `user://<n>` tokens on a row cite the user messages it serves"},
            "phases": {"type": "array", "items": {"type": "object"}, "description": "init: [{name, items: [label]}]"},
            "items": {"type": "array", "items": {"type": "string"}, "description": "init (flat, one phase) or append: labels to add"},
            "phase": {"type": "string", "description": "append: the phase (created if missing); done/drop/rm: every item in it"},
            "under": {"type": "string", "description": "append: the parent label the items nest under"},
            "id": {"type": "string", "description": "the id from the todos line, e.g. t3; or use label"},
            "label": {"type": "string", "description": "start/done/drop/block/unblock/rm: the item, verbatim"},
            "check": {"type": "string", "description": "start: a command done runs; closed only on exit 0; never replaced"},
            "evidence": {"type": "string", "description": "done: required unless the row has a check; the command in backticks and the output line that proves it"},
            "reason": {"type": "string", "description": "drop: why the item no longer applies"},
            "on": {"type": "string", "description": "block: who it waits on: user, external, child, or an address: `clock://at <ISO time>`, `exec://<command>?every=30s`, `file://<path>`, `channel://<name>`; the first `filter` match unblocks"},
            "filter": {"type": "string", "description": "block: `key=value&…` matched exactly, or a substring; `ok=true` waits for an exec to pass"},
            "watch": {"type": "object", "description": "block: durable watcher {probe, every?, success?, fail?, fail_probe?, progress?, stall?, timeout?}"},
            "note": {"type": "string", "description": "block: what would unblock it"},
            "options": {"type": "array", "items": {"type": "object"}, "description": "block on user: 3 to 5 answers [{id, label, preview?}] the user picks one of by number, id or label; a preview is light, at most 2048 bytes"},
            "touched": {"type": "integer", "description": "the touched counter you last saw; a stale value still applies, and a set keeps unnamed rows"}
        }
    })
}

#[derive(Debug, thiserror::Error)]
pub enum ArgError {
    #[error("op is required; a full call looks like {}", example("done"))]
    NoOp,
    #[error(
        "unknown op {got:?}; legal ops are {}; a full call looks like {}",
        OPS.join(", "),
        example("done")
    )]
    UnknownOp { got: String },
    #[error(
        "op is required; legal ops are {}; a full call looks like {{\"op\": \"done\", \"id\": {}, \"evidence\": {}}}",
        OPS.join(", "),
        Value::from(id.as_str()),
        Value::from(evidence.as_str())
    )]
    EvidenceOnly { id: TodoLabel, evidence: String },
    #[error("{op} requires {field:?}; a full {op} call looks like {}", example(op))]
    Missing {
        op: &'static str,
        field: &'static str,
    },
    #[error(
        "{op} argument {field:?} is malformed: {cause}; a full {op} call looks like {}",
        example(op)
    )]
    Malformed {
        op: &'static str,
        field: &'static str,
        cause: String,
    },
}

fn example(op: &str) -> &'static str {
    match op {
        "set" => r###"{"op": "set", "list": "## Phase\n- [ ] first task\n- [ ] second task"}"###,
        "init" => r###"{"op": "init", "phases": [{"name": "Phase", "items": ["first task"]}]}"###,
        "append" => r###"{"op": "append", "items": ["another task"]}"###,
        "start" => r###"{"op": "start", "id": "t1"}"###,
        "drop" => r###"{"op": "drop", "id": "t1", "reason": "out of scope"}"###,
        "block" => r###"{"op": "block", "id": "t1", "on": "user", "note": "which file?"}"###,
        "unblock" => r###"{"op": "unblock", "id": "t1"}"###,
        "rm" => r###"{"op": "rm", "id": "t1"}"###,
        // Done, and the op a call lost: all 17 `op is required` in the v4 sweep were done calls.
        _ => r###"{"op": "done", "id": "t1", "evidence": "`make check` all targets ok"}"###,
    }
}

fn string(args: &Map<String, Value>, field: &'static str) -> Option<String> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn check(args: &Map<String, Value>) -> Result<Option<String>, ArgError> {
    match args.get("check") {
        None | Some(Value::Null | Value::String(_)) => Ok(string(args, "check")),
        Some(value) => Err(ArgError::Malformed {
            op: "start",
            field: "check",
            cause: format!("{value} is not a command; give a non-empty string or leave check out"),
        }),
    }
}

fn need_string(
    args: &Map<String, Value>,
    op: &'static str,
    field: &'static str,
) -> Result<String, ArgError> {
    string(args, field).ok_or(ArgError::Missing { op, field })
}

fn named(args: &Map<String, Value>) -> Option<String> {
    string(args, "id").or_else(|| string(args, "label"))
}

fn label(args: &Map<String, Value>, op: &'static str) -> Result<TodoLabel, ArgError> {
    let needle = named(args).ok_or(ArgError::Missing { op, field: "label" })?;
    // A whole text past the cap names its row by that row's own digest label; a copied label (its
    // `…` too) or an id-led line is cut plainly, and the lookup matches it against the note.
    let (needle, _) = yi_types::todo::split_cited(needle.trim());
    let id_led = (needle.split_once(' ')).is_some_and(|(id, _)| TodoId::parse(id).is_some());
    let shown = needle.trim_end_matches('…').trim_end();
    let label = if id_led || shown.chars().count() <= TODO_LABEL_MAX {
        let head: String = needle.chars().take(TODO_LABEL_MAX).collect();
        TodoLabel::new(head.trim_end())
    } else {
        Todo::from_text(needle).map(|item| item.label)
    };
    label.map_err(|cause| ArgError::Malformed {
        op,
        field: "label",
        cause: cause.to_string(),
    })
}

/// `items`, which the v4 sweep's models also sent as `todos`.
fn item_list(args: &Map<String, Value>) -> Option<&Vec<Value>> {
    args.get("items")
        .or_else(|| args.get("todos"))
        .and_then(Value::as_array)
}

fn items(args: &Map<String, Value>, op: &'static str) -> Result<Vec<Todo>, ArgError> {
    let field = "items";
    let raw = item_list(args).ok_or(ArgError::Missing { op, field })?;
    raw.iter()
        .map(|value| {
            value
                .as_str()
                .or_else(|| value.get("label").and_then(Value::as_str))
                .ok_or_else(|| ArgError::Malformed {
                    op,
                    field,
                    cause: "every item is a string".to_owned(),
                })
                .and_then(|text| {
                    Todo::from_text(text).map_err(|cause| ArgError::Malformed {
                        op,
                        field,
                        cause: cause.to_string(),
                    })
                })
        })
        .collect()
}

fn phase(args: &Map<String, Value>, op: &'static str) -> Result<Option<PhaseName>, ArgError> {
    string(args, "phase")
        .map(|name| {
            PhaseName::new(name).map_err(|cause| ArgError::Malformed {
                op,
                field: "phase",
                cause: cause.to_string(),
            })
        })
        .transpose()
}

fn target(args: &Map<String, Value>, op: &'static str) -> Result<Target, ArgError> {
    if named(args).is_some() {
        return Ok(Target::Label(label(args, op)?));
    }
    Ok(phase(args, op)?.map_or(Target::All, Target::Phase))
}

/// The op the fields name on their own: `list` is set, `items` is append, a named item
/// with `evidence`/`reason`/`on` is done/drop/block; anything else stays a refusal.
pub fn infer_op(args: &Map<String, Value>) -> Option<&'static str> {
    let list = string(args, "list").is_some();
    let items = args
        .get("items")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    if args.is_empty() {
        return Some("view");
    }
    match (list, items, named(args).is_some()) {
        (true, false, false) => Some("set"),
        (false, true, false) => Some("append"),
        (false, false, true) if args.contains_key("evidence") => Some("done"),
        (false, false, true) if string(args, "reason").is_some() => Some("drop"),
        (false, false, true) if string(args, "on").is_some() || args.contains_key("watch") => {
            Some("block")
        }
        _ => None,
    }
}

/// Incident: four F0e `done` calls wrote `{"done": "t3", …}`; for an op whose one argument is
/// the item that has a single reading, so it becomes `op` plus `id` (#474).
pub fn unkey_op(args: &Map<String, Value>) -> Cow<'_, Map<String, Value>> {
    const ID_OPS: [&str; 6] = ["start", "done", "drop", "block", "unblock", "rm"];
    if args.contains_key("op") {
        return Cow::Borrowed(args);
    }
    let found = args.iter().find_map(|(key, value)| {
        let op = ID_OPS.iter().find(|op| **op == key.as_str())?;
        Some((*op, value.as_str()?.to_owned()))
    });
    // A run-5 call named the todo twice, `{"done": X, "label": X}`; a key naming another is no op.
    let Some((op, id)) = found.filter(|(_, id)| named(args).is_none_or(|name| name == *id)) else {
        return Cow::Borrowed(args);
    };
    let mut fixed = args.clone();
    fixed.remove(op);
    fixed.insert("op".to_owned(), Value::String(op.to_owned()));
    if named(args).is_none() {
        fixed.insert("id".to_owned(), Value::String(id));
    }
    Cow::Owned(fixed)
}

fn arms_a_wait(word: &str) -> bool {
    let word = word.trim_matches(|ch: char| {
        matches!(
            ch,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '.'
        )
    });
    word.starts_with(crate::schedule::clock::CLOCK_SCHEME)
        || crate::schedule::channel::check_address(word).is_ok()
}

/// Incident: `on: "9am"` was stored as the blocker `Other`, which arms no wait, and the agent told
/// the user the reminder was set; so a blocker naming a time is refused with the address it needs.
fn names_a_time(word: &str) -> bool {
    let lower = word.to_lowercase();
    word.starts_with("at ")
        || word.starts_with("clock:")
        || crate::schedule::parse_local_ms(word, &crate::schedule::Zone::local()).is_some()
        || crate::schedule::parse_schedule(word, yi_session::now_ms()).is_ok()
        || a_clock_shape(&lower)
        || lower.starts_with("in a ")
        || lower.starts_with("in an ")
        || a_day(&lower)
        || [
            "tomorrow", "tonight", "today", "noon", "midnight", "o'clock",
        ]
        .iter()
        .any(|part| lower.contains(part))
}

/// A digit run that is a clock (`9:30`, `9am`) or a duration (`30min`, `2 hours`), never a bare
/// number: `on: "thread 42"` and `on: "patch-3"` are ordinary blockers and stay `Other`.
fn a_clock_shape(lower: &str) -> bool {
    let words: Vec<&str> = lower.split_whitespace().collect();
    words.iter().any(|word| a_clock_word(word))
        || words
            .windows(2)
            .any(|pair| a_clock_word(&format!("{}{}", pair[0], pair[1])))
}

const UNITS: [&str; 10] = [
    "m", "min", "mins", "minute", "minutes", "h", "hr", "hrs", "hour", "hours",
];

fn a_clock_word(word: &str) -> bool {
    let word = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != ':');
    let rest = word.trim_start_matches(|ch: char| ch.is_ascii_digit());
    if rest.len() == word.len() {
        return false;
    }
    let rest = rest.trim_end_matches('.');
    if let Some(after) = rest.strip_prefix(':') {
        return after.chars().take(2).count() == 2
            && after.chars().take(2).all(|ch| ch.is_ascii_digit());
    }
    let rest = rest.trim_start_matches(|ch: char| ch.is_ascii_digit());
    ["am", "pm"].contains(&rest) || UNITS.contains(&rest)
}

/// Invariant: `BlockedOn::Other` arms nothing, so a blocker word naming a day is refused too.
fn a_day(lower: &str) -> bool {
    const DAYS: [&str; 7] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().any(|word| {
        DAYS.contains(word)
            || [
                "eod", "weekend", "weekday", "evening", "tomorrow", "tonight",
            ]
            .contains(word)
    }) || (words.contains(&"next") && words.contains(&"week"))
}

fn refuse_a_wait_outside_on(op: &str, args: &Map<String, Value>) -> Result<(), ArgError> {
    // Incident: `set` with `on=exec://…` left the row running and armed nothing, while the agent
    // told the user the watch was live.
    if op != "block" && (args.contains_key("on") || args.contains_key("watch")) {
        let field = if args.contains_key("watch") {
            "watch"
        } else {
            "on"
        };
        return Err(ArgError::Malformed {
            op: "block",
            field,
            cause: format!("`{field}` belongs to block, not {op}: make the item, then block it"),
        });
    }
    // Incident: a wait written in `note`, or as the value of `block`, left no `on`, so the row
    // waited on the user, nothing fired, and the agent told the user the reminder was set.
    if op == "block" && !args.contains_key("on") && !args.contains_key("watch") {
        for field in ["note", "block"] {
            let Some(text) = string(args, field) else {
                continue;
            };
            let cause = if text.split_whitespace().any(arms_a_wait) {
                format!(
                    "`{field}` names an address, but only `on` arms one, so nothing would fire; \
                     pass on=<the address>, or on=user if it waits on the user"
                )
            } else if text.split_whitespace().any(names_a_time) || names_a_time(&text) {
                format!(
                    "`{field}` names a time, but only `on` arms one, so nothing would fire; \
                     pass on=`clock://at <ISO time>`, or on=user if it waits on the user"
                )
            } else {
                continue;
            };
            return Err(ArgError::Malformed {
                op: "block",
                field,
                cause,
            });
        }
    }
    Ok(())
}

pub fn parse_op(args: &Map<String, Value>) -> Result<Op, ArgError> {
    let args = &unkey_op(args);
    let op = string(args, "op")
        .or_else(|| infer_op(args).map(str::to_owned))
        .ok_or(ArgError::NoOp)?;
    let list = string(args, "list").is_some();
    let op = match op.as_str() {
        // An init carrying set's checklist, or a set carrying init's items, meant the other.
        "init" if list && item_list(args).is_none() && !args.contains_key("phases") => "set",
        "set" if !list && item_list(args).is_some() => "init",
        given => given,
    };
    refuse_a_wait_outside_on(op, args)?;
    Ok(match op {
        "set" => Op::Set {
            list: need_string(args, "set", "list")?,
        },
        "init" => {
            let phases = match args.get("phases").and_then(Value::as_array) {
                Some(raw) => {
                    raw.iter()
                        .map(|value| {
                            let object = value.as_object().ok_or(ArgError::Malformed {
                                op: "init",
                                field: "phases",
                                cause: "every phase is {name, items}".to_owned(),
                            })?;
                            let name = PhaseName::new(need_string(object, "init", "name")?)
                                .map_err(|cause| ArgError::Malformed {
                                    op: "init",
                                    field: "name",
                                    cause: cause.to_string(),
                                })?;
                            Ok((name, items(object, "init")?))
                        })
                        .collect::<Result<Vec<_>, ArgError>>()?
                }
                None => vec![(
                    phase(args, "init")?.unwrap_or(PhaseName::new(super::DEFAULT_PHASE).map_err(
                        |cause| ArgError::Malformed {
                            op: "init",
                            field: "phase",
                            cause: cause.to_string(),
                        },
                    )?),
                    items(args, "init")?,
                )],
            };
            Op::Init { phases }
        }
        "append" => Op::Append {
            phase: phase(args, "append")?,
            under: string(args, "under")
                .map(|text| {
                    TodoLabel::new(text).map_err(|cause| ArgError::Malformed {
                        op: "append",
                        field: "under",
                        cause: cause.to_string(),
                    })
                })
                .transpose()?,
            items: items(args, "append")?,
        },
        "start" => Op::Start {
            label: label(args, "start")?,
            check: check(args)?,
        },
        "done" => Op::Done {
            target: target(args, "done")?,
            evidence: string(args, "evidence"),
        },
        "drop" => Op::Drop {
            target: target(args, "drop")?,
            reason: need_string(args, "drop", "reason")?,
        },
        "block" => Op::Block {
            label: label(args, "block")?,
            on: if let Some(watch) = args.get("watch") {
                BlockedOn::Watch(Box::new(parse_watch(watch)?))
            } else {
                match BlockedOn::from_word(string(args, "on").as_deref()) {
                    BlockedOn::Channel { address, .. } => {
                        crate::schedule::channel::check_address(&address).map_err(|cause| {
                            ArgError::Malformed {
                                op: "block",
                                field: "on",
                                cause,
                            }
                        })?;
                        BlockedOn::Channel {
                            address,
                            filter: string(args, "filter"),
                        }
                    }
                    // Incident: `at 2026-11-02T09:00:00-08:00` with no scheme was kept as a blocker
                    // nothing fires, and the agent told the user the reminder was set.
                    BlockedOn::Other(word) if names_a_time(&word) => {
                        let instant = word.strip_prefix("at ").filter(|rest| {
                            crate::schedule::parse_local_ms(rest, &crate::schedule::Zone::local())
                                .is_some()
                        });
                        let suggested = instant.map_or_else(
                            || {
                                "clock://at <ISO time>, e.g. clock://at 2026-11-02T09:00:00"
                                    .to_owned()
                            },
                            |rest| format!("clock://at {rest}"),
                        );
                        return Err(ArgError::Malformed {
                            op: "block",
                            field: "on",
                            cause: format!(
                                "`{word}` is a time, so nothing would fire it; write `{suggested}`"
                            ),
                        });
                    }
                    on => on,
                }
            },
            note: need_string(args, "block", "note")?,
            ask: crate::plan::ask::parse(
                args.get("options"),
                !args.contains_key("watch") && string(args, "on").is_none_or(|on| on == "user"),
            )
            .map_err(|cause| ArgError::Malformed {
                op: "block",
                field: "options",
                cause,
            })?
            .map(Box::new),
        },
        "unblock" => Op::Unblock {
            label: label(args, "unblock")?,
            answer: None,
        },
        "rm" => Op::Rm {
            target: target(args, "rm")?,
        },
        "view" => Op::View,
        other => {
            return Err(ArgError::UnknownOp {
                got: other.to_owned(),
            });
        }
    })
}

#[derive(Debug, thiserror::Error)]
pub enum TodoToolError {
    #[error(transparent)]
    Arg(#[from] ArgError),
    #[error(transparent)]
    Todo(#[from] TodoError),
    #[error("{0}")]
    Plan(String),
    #[error(
        "rm cannot remove {0:?}: the runtime added it after edits; `drop` it with the reason the change has no surface to drive"
    )]
    DriveRow(String),
}

pub struct TodoTool {
    store: Arc<TodoStore>,
    checker: crate::goal::Checker,
}

impl TodoTool {
    pub fn new(store: Arc<TodoStore>) -> Self {
        Self {
            store,
            checker: crate::goal::Checker::default(),
        }
    }

    pub fn with_checker(mut self, checker: crate::goal::Checker) -> Self {
        self.checker = checker;
        self
    }

    fn parse(&self, args: &Map<String, Value>) -> Result<Op, ArgError> {
        parse_op(args).map_err(|error| match error {
            ArgError::NoOp => self.evidence_only(args).unwrap_or(ArgError::NoOp),
            other => other,
        })
    }

    /// Incident: a GLM session sent `{"evidence": …}` alone ten times, each refused with t1 and
    /// another command's evidence; the repair names the one running item and keeps the evidence.
    fn evidence_only(&self, args: &Map<String, Value>) -> Option<ArgError> {
        let evidence = string(args, "evidence")?;
        self.store.resync();
        let list = self.store.list();
        let mut running = list
            .items()
            .filter(|item| TodoStateName::of(&item.state) == TodoStateName::Running);
        let (Some(one), None) = (running.next(), running.next()) else {
            return None;
        };
        Some(ArgError::EvidenceOnly {
            id: super::id_needle(one),
            evidence,
        })
    }

    /// The rows a `done` at `target` closes that carry a check, with the command each one runs.
    fn commands_for(&self, target: &Target) -> Vec<(TodoLabel, String)> {
        self.store.resync();
        let list = self.store.list();
        let rows = super::check::targeted(&list, target).unwrap_or_default();
        (rows.into_iter())
            .filter(|item| !item.state.is_terminal() && super::done::reaches(target, item))
            .filter_map(|item| {
                super::check::command_of(item).map(|command| (item.label.clone(), command))
            })
            .collect()
    }

    /// The check a call carries: a `start`'s is probed before the row is written, a `done`'s is
    /// run and its row closed only on exit 0, so a red keeps the row running with its output.
    fn checked(&self, op: &mut Op, context: &ToolContext) -> Result<Option<String>, TodoToolError> {
        match op {
            Op::Start {
                check: Some(command),
                ..
            } => match self.checker.probe(command, &context.cwd) {
                Some(reason) => Err(TodoError::Check { reason }.into()),
                None => Ok(None),
            },
            Op::Done { target, evidence } => {
                if let Some(held) =
                    super::done::drive_held(&self.store, target, evidence.as_deref())
                {
                    return Ok(Some(held));
                }
                let rows = self.commands_for(target);
                if rows.is_empty() {
                    return Ok(None);
                }
                let passed = evidence.clone().or_else(|| Some("check passed".to_owned()));
                self.store.admits(Op::Done {
                    target: target.clone(),
                    evidence: passed,
                })?;
                let mut red: Option<String> = None;
                for (label, command) in &rows {
                    let ran =
                        super::check::run(command, &context.cwd, &context.cancelled, &self.checker)
                            .map_err(|reason| TodoError::Check { reason })?;
                    let green = ran.green;
                    self.store.apply(
                        Op::MarkCheck {
                            label: label.clone(),
                            last: ran.last,
                        },
                        None,
                    )?;
                    if !green {
                        let view = ran.view;
                        red = Some(format!(
                            "(done held: check `{command}` has not passed, so the row stays running)\n{view}"
                        ));
                    }
                }
                match red {
                    None => {
                        *evidence = Some(
                            (rows.into_iter())
                                .map(|(_, command)| format!("check `{command}` passed"))
                                .collect::<Vec<_>>()
                                .join("; "),
                        );
                        Ok(None)
                    }
                    Some(text) => Ok(Some(format!(
                        "{text}\n{}",
                        text::render(&self.store.list())
                    ))),
                }
            }
            _ => Ok(None),
        }
    }

    fn run(
        &self,
        args: &Map<String, Value>,
        context: &ToolContext,
    ) -> Result<String, TodoToolError> {
        let (mut args, mut said) = (args.clone(), Vec::new());
        crate::plan::ask::few_options(&mut args, &mut said);
        let args = &args;
        let mut op = self.store.aim(self.parse(args)?)?;
        let hint = match &op {
            Op::Block { on, ask, .. } if wants_own_fault_hint(on, ask.is_some()) => {
                format!("\nnote: {OWN_FAULT_HINT}")
            }
            _ => String::new(),
        };
        let mut inferred = if string(args, "op").as_deref() == Some(op.name()) {
            String::new()
        } else {
            format!("(op inferred: {})\n", op.name())
        };
        for line in said {
            inferred.push_str(&format!("({line})\n"));
        }
        if let Some(carried) = self.store.carry(&op) {
            let text = carried.map_err(TodoToolError::Plan)?;
            return Ok(format!(
                "{inferred}(the plan tool's {} on the plan's list)\n{text}{hint}",
                op.name()
            ));
        }
        let drive = super::done::drive_row(&self.store, &op);
        if let (Some(row), Op::Rm { .. }) = (&drive, &op) {
            return Err(TodoToolError::DriveRow(row.label.to_string()));
        }
        if let Some(text) = self.checked(&mut op, context)? {
            return Ok(format!("{inferred}{text}"));
        }
        let drive_note = match (drive, &op) {
            (Some(_), Op::Start { .. }) => super::done::DRIVE_START_NOTE,
            _ => "",
        };
        let expected = args.get("touched").and_then(Value::as_u64);
        let whole = matches!(op, Op::Set { .. } | Op::Init { .. });
        let again = matches!(op, Op::Done { .. });
        let applied = match self.store.apply(op, expected) {
            Err(TodoError::Illegal {
                op: "done",
                from: TodoStateName::Done,
                ..
            }) if again => {
                let mut seen = self.store.apply(Op::View, None)?;
                seen.notes
                    .push("it was already done, so nothing changed".to_owned());
                seen
            }
            other => other?,
        };
        let body = if applied.changed && !whole {
            text::render_change(&applied.before, &applied.list)
        } else {
            text::render(&applied.list)
        };
        let gone: Vec<&Todo> = applied
            .before
            .items()
            .filter(|item| !applied.list.items().any(|kept| kept.label == item.label))
            .filter(|item| item.extra.contains_key(mirror::PLAN_KEY))
            .collect();
        let replaced = match gone
            .first()
            .and_then(|item| item.extra.get(mirror::PLAN_KEY))
        {
            Some(plan) => format!(
                "(replaced plan {}'s {} rows; that plan is no longer open)\n",
                plan.as_str().unwrap_or_default(),
                gone.len()
            ),
            None => String::new(),
        };
        let notes: String = (applied.notes.iter())
            .map(|note| format!("\nnote: {note}"))
            .collect();
        Ok(format!(
            "{inferred}{replaced}{body}\ntouched: {}{notes}{drive_note}{hint}",
            applied.touched
        ))
    }
}

impl Tool for TodoTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn schema(&self) -> Value {
        schema()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Ledger
    }

    fn irreversible(&self, _input: &Map<String, Value>) -> bool {
        false
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        self.parse(input)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn arms(&self, input: &Map<String, Value>) -> Vec<String> {
        match parse_op(input) {
            Ok(Op::Block { on, .. }) => crate::schedule::clock::armed_commands_of(&on),
            Ok(Op::Start {
                check: Some(command),
                ..
            }) => vec![command],
            Ok(Op::Done { target, .. }) => (self.commands_for(&target).into_iter())
                .map(|(_, command)| command)
                .collect(),
            _ => Vec::new(),
        }
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        match self.run(&input, context) {
            Ok(text) => {
                let mut output = text_output(text);
                let list = || serde_json::to_value(self.store.list()).unwrap_or(Value::Null);
                output.value = context.program.then(list);
                output
            }
            Err(error) => {
                let kind = match &error {
                    TodoToolError::Arg(_) => yi_types::event::ToolErrorKind::InvalidArgs,
                    TodoToolError::Todo(error) => error.kind(),
                    TodoToolError::Plan(_) => yi_types::event::ToolErrorKind::ToolError,
                    TodoToolError::DriveRow(_) => yi_types::event::ToolErrorKind::Verdict,
                };
                error_output_kind(error.to_string(), kind)
            }
        }
    }
}

fn parse_duration_field(
    obj: &Map<String, Value>,
    name: &'static str,
    ms_name: &'static str,
) -> Result<Option<u64>, ArgError> {
    let raw = obj.get(name).or_else(|| obj.get(ms_name));
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => num.as_u64().map(Some).ok_or_else(|| ArgError::Malformed {
            op: "block",
            field: "watch",
            cause: format!("watch.{name} must be a non-negative integer or duration string"),
        }),
        Some(Value::String(text)) => crate::schedule::watcher::parse_duration_ms(text)
            .map(Some)
            .map_err(|cause| ArgError::Malformed {
                op: "block",
                field: "watch",
                cause,
            }),
        Some(other) => Err(ArgError::Malformed {
            op: "block",
            field: "watch",
            cause: format!(
                "watch.{name} must be a duration string (e.g. 60s, 5m) or ms integer, got {other}"
            ),
        }),
    }
}

fn parse_watch(value: &Value) -> Result<yi_types::schedule::WatcherSpec, ArgError> {
    let obj = value.as_object().ok_or_else(|| ArgError::Malformed {
        op: "block",
        field: "watch",
        cause: "watch must be an object with at least `probe`".to_owned(),
    })?;
    let probe = string(obj, "probe").ok_or_else(|| ArgError::Malformed {
        op: "block",
        field: "watch",
        cause: "watch.probe is required and must be a non-empty command string".to_owned(),
    })?;
    let spec = yi_types::schedule::WatcherSpec {
        probe,
        every_ms: parse_duration_field(obj, "every", "every_ms")?,
        timeout_ms: parse_duration_field(obj, "timeout", "timeout_ms")?,
        success: string(obj, "success"),
        fail: string(obj, "fail"),
        fail_probe: string(obj, "fail_probe"),
        progress: string(obj, "progress"),
        stall_ms: parse_duration_field(obj, "stall", "stall_ms")?,
        extra: Map::new(),
    };
    crate::schedule::watcher::validate_spec(&spec).map_err(|cause| ArgError::Malformed {
        op: "block",
        field: "watch",
        cause,
    })?;
    Ok(spec)
}
