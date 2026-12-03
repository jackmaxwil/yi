//! What a turn landed: the count the todo nudges and the drive row rest on, and the look at
//! the files that stands behind it.

use yi_types::message::{AgentMessage, Content};

use super::{
    CLOSED_LIST_TEXT, Cycle, NUDGE_CUSTOM_TYPE, commands_of, custom, first_list_text,
    mutating_command, nudge_text, quiet_turn,
};
use crate::todo::{TodoStore, tool};

/// One call's share of the landed count: an edit or write lands, a bash lands when its command
/// mutates, a todo call touches the list; the model's calls and a cell's are counted alike.
fn count_call(tool: &str, mutating: bool, (landed, todo_touched): (&mut u32, &mut bool)) {
    match tool {
        tool::NAME => *todo_touched = true,
        "edit" | "write" => *landed = landed.saturating_add(1),
        "bash" if mutating => *landed = landed.saturating_add(1),
        _ => {}
    }
}

pub fn landed(message: &AgentMessage, results: &[AgentMessage]) -> (u32, bool) {
    let commands = commands_of(message);
    let labelled = crate::ride::labelled(message);
    let mut landed = 0_u32;
    let mut todo_touched = false;
    for result in results {
        let AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            is_error,
            details,
            ..
        } = result
        else {
            continue;
        };
        // A cell that raised after its edits still made them: each row carries its own `ok`.
        // A row that outlived its cell was started by an earlier turn, so this one is not credited.
        for call in yi_context::nested_calls(details.as_ref())
            .iter()
            .filter(|call| call.ok && !call.outlived)
        {
            let ran = call.command.as_deref().is_some_and(mutating_command);
            count_call(&call.tool, ran, (&mut landed, &mut todo_touched));
        }
        if yi_types::event::shown_failed(
            *is_error,
            details.as_ref().unwrap_or(&serde_json::Value::Null),
        ) {
            continue;
        }
        let ran =
            (commands.iter()).any(|(id, command)| id == tool_call_id && mutating_command(command));
        count_call(tool_name, ran, (&mut landed, &mut todo_touched));
        todo_touched |= labelled.contains(&tool_call_id.as_str());
    }
    (landed, todo_touched)
}

/// Where the session keeps files of its own: patching its held answer draft is not work to drive.
pub struct Own {
    pub cwd: std::path::PathBuf,
    pub spills: std::path::PathBuf,
}

fn own_edits(snapshot: &yi_loop::TurnSnapshot, own: &Own) -> u32 {
    let AgentMessage::Assistant { content, .. } = snapshot.message else {
        return 0;
    };
    let landed = |call: &str| {
        (snapshot.tool_results.iter()).any(|result| {
            matches!(result, AgentMessage::ToolResult { tool_call_id, is_error: false, .. } if tool_call_id == call)
        })
    };
    let mine = |name: &str, arguments: &serde_json::Map<String, serde_json::Value>| {
        let text = |key: &str| arguments.get(key).and_then(serde_json::Value::as_str);
        let paths: Vec<String> = match (name, text("path"), text("patch")) {
            ("write" | "edit", Some(path), _) => vec![path.to_owned()],
            ("edit", None, Some(patch)) => (yi_tools::hashline::input::Patch::parse(patch, None))
                .map(|patch| {
                    patch
                        .sections
                        .into_iter()
                        .map(|section| section.path)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let inside = |path: &String| own.cwd.join(path).starts_with(&own.spills);
        !paths.is_empty() && paths.iter().all(inside)
    };
    let count = (content.iter())
        .filter(|block| {
            matches!(block, Content::ToolCall { id, name, arguments, .. } if landed(id) && mine(name, arguments))
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn drive_turn(
    todos: &TodoStore,
    cycle: &mut Cycle,
    own: Option<&Own>,
    snapshot: &yi_loop::TurnSnapshot,
    landed: u32,
    unmoved: &mut dyn FnMut() -> bool,
) -> Option<String> {
    let project = own.is_some_and(|own| landed > own_edits(snapshot, own));
    crate::todo::done::insert_drive(todos, project, &mut cycle.drive_inserted, unmoved)
}

/// One turn, once the loop has its results: the drive row and the nudges that say work landed.
pub(super) fn observe(
    snapshot: &yi_loop::TurnSnapshot,
    cycle: &mut Cycle,
    (todos, own, moved): (
        &TodoStore,
        Option<&Own>,
        Option<&crate::checkpoint::TreeProbe>,
    ),
    deliver: &dyn Fn(AgentMessage),
) {
    let (landed, touched) = landed(snapshot.message, snapshot.tool_results);
    // The probe may wait on a capture, so one turn asks it at most once.
    let mut asked = None;
    let mut unmoved =
        || *asked.get_or_insert_with(|| moved.and_then(|probe| probe()) == Some(false));
    if let Some(note) = drive_turn(todos, cycle, own, snapshot, landed, &mut unmoved) {
        deliver(custom(NUDGE_CUSTOM_TYPE, note, false));
    }
    if touched {
        cycle.touched();
        return;
    }
    let list = todos.list();
    if crate::todo::mirror::plan_of(&list).is_some() {
        return;
    }
    let progress = list.progress();
    if progress.total > 0 && progress.open.saturating_add(progress.blocked) == 0 {
        let quiet = quiet_turn(snapshot.message, snapshot.tool_results);
        let key = format!("{}/{}", progress.done, progress.total);
        if cycle.quiet(quiet, &key) {
            deliver(custom(
                NUDGE_CUSTOM_TYPE,
                CLOSED_LIST_TEXT.to_owned(),
                false,
            ));
        }
        return;
    }
    if landed == 0 {
        return;
    }
    if progress.total == 0 {
        if cycle.first_list(landed) {
            cycle.first_listed = !unmoved();
            if cycle.first_listed {
                deliver(custom(NUDGE_CUSTOM_TYPE, first_list_text(), false));
            }
        }
    } else if progress.open > 0 && (!cycle.work_due(landed) || !unmoved()) && cycle.work(landed) {
        deliver(custom(NUDGE_CUSTOM_TYPE, nudge_text(&list), false));
    }
}
