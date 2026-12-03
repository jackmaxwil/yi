use yi_types::plan::doc::{Todo, TodoLabel, TodoState};
use yi_types::todo::{DRIVE_KEY, TodoList};

use super::{Op, Target, TodoError, TodoStore, each_target, illegal, named, resolve, text};

/// A `done` closes the rows it names, and nothing else: a bare `done` closes pending rows only, so
/// a row waiting on the user keeps its ask and the result note names every row it kept.
pub(super) fn done(
    list: &mut TodoList,
    target: &Target,
    evidence: Option<String>,
    notes: &mut Vec<String>,
) -> Result<(), TodoError> {
    let evidence = evidence
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    if let Target::Label(label) = target {
        let open = open_children(list, label)?;
        if !open.is_empty() {
            return Err(TodoError::ParentOpen {
                label: label.to_string(),
                open: open.join(", "),
            });
        }
    }
    let by_name = matches!(target, Target::Label(_));
    let mut kept: Vec<String> = Vec::new();
    each_target(list, target, |item| {
        let closed = item.state.is_terminal();
        if matches!(item.state, TodoState::Other(_)) || (by_name && closed) {
            return Err(illegal("done", item));
        }
        if closed {
            return Ok(());
        }
        if !reaches(target, item) {
            kept.push(named(item));
            return Ok(());
        }
        if evidence.is_none() {
            return Err(TodoError::NoEvidence {
                label: item.label.to_string(),
            });
        }
        item.state = TodoState::Done {
            output: None,
            resolution: None,
        };
        item.note = None;
        item.evidence.clone_from(&evidence);
        Ok(())
    })?;
    if !kept.is_empty() {
        notes.push(format!(
            "{} kept blocked: a done with no target closes pending rows only, so close each by name or `unblock` it",
            kept.join(", ")
        ));
    }
    Ok(())
}

pub(super) fn reaches(target: &Target, item: &Todo) -> bool {
    !(matches!(target, Target::All) && matches!(item.state, TodoState::Blocked { .. }))
}

fn open_children(list: &mut TodoList, label: &TodoLabel) -> Result<Vec<String>, TodoError> {
    let item = resolve(list, label)?;
    Ok(item
        .children
        .iter()
        .filter(|child| !child.state.is_terminal())
        .map(|child| format!("{:?}", child.label.as_str()))
        .collect())
}

pub const DRIVE_LABEL: &str = "Drive it live: run what changed, capture its text and a picture";
pub const NO_PICTURE: &str = "no picture:";
const DRIVE_ACTOR: &str = "drive";
const VERIFY_SKILL: &str = "read(\"yi://skills/verify\")";

pub fn is_drive(item: &Todo) -> bool {
    item.extra.contains_key(DRIVE_KEY)
}

/// Invariant: one drive row per prompt; a `set` that drops it brings it back on the next edit.
pub fn insert_drive(
    todos: &TodoStore,
    landed: bool,
    inserted: &mut bool,
    unmoved: &mut dyn FnMut() -> bool,
) -> Option<String> {
    let list = todos.list();
    if !landed || list.progress().total == 0 || super::mirror::plan_of(&list).is_some() {
        return None;
    }
    let rows: Vec<&Todo> = list.items().filter(|item| is_drive(item)).collect();
    if rows.iter().any(|item| !item.state.is_terminal()) || (*inserted && !rows.is_empty()) {
        return None;
    }
    // Asked last: the answer may wait on a capture, and every cheaper reason not to add comes first.
    if unmoved() {
        return None;
    }
    let label = match rows.len() {
        0 => DRIVE_LABEL.to_owned(),
        count => format!("{DRIVE_LABEL} ({})", count.saturating_add(1)),
    };
    let mut row = Todo::pending(TodoLabel::new(label.clone()).ok()?);
    row.extra
        .insert(DRIVE_KEY.to_owned(), serde_json::Value::Bool(true));
    let applied = (todos.apply_as(
        Op::Append {
            phase: None,
            under: None,
            items: vec![row],
        },
        None,
        DRIVE_ACTOR,
    ))
    .ok()?;
    *inserted = true;
    let name = (applied.list.items())
        .find(|item| item.label.as_str() == label)
        .map_or(label, text::name);
    Some(format!(
        "Work landed, so the runtime added {name} to the todo list. Before the answer, run what you changed the way its user would, quote its output, and get a picture of it into this session; how, for each kind of program: {VERIFY_SKILL}. A change with no surface to run (a comment, a rename the compiler checks) drops it with that reason."
    ))
}

fn no_picture_surface(evidence: &str) -> bool {
    let Some((_, rest)) = evidence.split_once(NO_PICTURE) else {
        return false;
    };
    let surface = rest
        .trim_start()
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default();
    matches!(
        surface.to_ascii_lowercase().as_str(),
        "cli" | "http" | "agent"
    )
}

pub fn drive_held(todos: &TodoStore, target: &Target, evidence: Option<&str>) -> Option<String> {
    let list = todos.list();
    let reached = (super::check::targeted(&list, target).unwrap_or_default())
        .into_iter()
        .any(|item| {
            is_drive(item) && !item.state.is_terminal() && super::done::reaches(target, item)
        });
    if !reached {
        return None;
    }
    let session = (todos.store)()?;
    let mut history = todos.history.lock().ok()?;
    let _ = history.claims_cached(&list, &session, todos.touched());
    let evidence = evidence.unwrap_or_default();
    let printed = (super::claims::quoted(evidence).iter()).any(|span| history.printed(span));
    let pictured = history.pictured() || no_picture_surface(evidence);
    let missing = match (printed, pictured) {
        (true, true) => return None,
        (false, _) => {
            "its evidence quotes no line a tool printed since the request: run the program and quote its output in backticks"
        }
        (true, false) => {
            "no picture of the program reached this session: read a screenshot of it, or write `no picture: <surface>` in the evidence when the surface has none (a CLI, an HTTP service, an agent run)"
        }
    };
    Some(format!(
        "(done held: the drive row stays open because {missing}; how: {VERIFY_SKILL})\n{}",
        text::render(&list)
    ))
}

pub const DRIVE_START_NOTE: &str = "\nnote: drive it the way its user would, quote its output and get a picture of it into this session; how: read(\"yi://skills/verify\")";

pub fn drive_row(todos: &TodoStore, op: &Op) -> Option<Todo> {
    let (Op::Start { label, .. }
    | Op::Rm {
        target: Target::Label(label),
    }) = op
    else {
        return None;
    };
    let list = todos.list();
    let rows = super::check::targeted(&list, &Target::Label(label.clone())).ok()?;
    (rows.into_iter())
        .find(|item| is_drive(item) && !item.state.is_terminal())
        .cloned()
}
