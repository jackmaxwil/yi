//! What one `plan` call changed, typed into the result's details so a screen draws its rows
//! from [`yi_types::plan_row::PlanCall`] and never parses the text the model reads.

use serde_json::{Map, Value};
use yi_types::plan::contract::{ItemVerdict, Resolution, Verdict};
use yi_types::plan::doc::{BlockedOn, Plan, Todo, TodoLabel, TodoState, TodoStateName, progress};
use yi_types::plan_row::{Change, Check, PlanCall, Refusal, RefusalKind, Step};

use super::authority::SubmitError;
use super::ops::{PlanEngine, PlanOpError};
use super::tool::PlanToolError;

/// A move the call asked for that did not land, held until the call's record is built.
pub(super) struct Tried {
    label: TodoLabel,
    refusal: Refusal,
    after: Option<TodoLabel>,
}

/// The refusal an error stands for, when it names a row; `args` is the call that was tried.
pub(super) fn tried(error: &PlanToolError, args: &Map<String, Value>) -> Option<Tried> {
    let (PlanToolError::Op(error) | PlanToolError::Submit(SubmitError::Op(error))) = error else {
        return None;
    };
    let (label, kind, wanted, checks, after) = match error {
        PlanOpError::Refused { label, verdict } => (
            label,
            RefusalKind::CheckFailed,
            TodoStateName::Done,
            checks(verdict),
            None,
        ),
        PlanOpError::ContractDrift { label } => (
            label,
            RefusalKind::ChecksChanged,
            TodoStateName::Done,
            Vec::new(),
            None,
        ),
        PlanOpError::UnmetEdge { label, after } => (
            label,
            RefusalKind::WaitsOn,
            TodoStateName::Running,
            Vec::new(),
            Some(after.clone()),
        ),
        other => {
            let label = named(other)?;
            let kind = RefusalKind::Other(other.code().to_owned());
            (label, kind, wanted(args, label), Vec::new(), None)
        }
    };
    Some(Tried {
        label: label.clone(),
        refusal: Refusal {
            wanted,
            kind,
            detail: error.to_string(),
            checks,
            after: None,
            waits: after.clone(),
            extra: Map::new(),
        },
        after,
    })
}

fn checks(verdict: &Verdict) -> Vec<Check> {
    (verdict.items.iter())
        .map(|item| {
            let detail = match &item.verdict {
                ItemVerdict::Pass => None,
                ItemVerdict::Fail { detail } => Some(detail.clone()),
                ItemVerdict::Abstain { reason } => Some(reason.clone()),
                ItemVerdict::Escalate { question } => Some(question.clone()),
            };
            Check {
                id: item.id.clone(),
                passed: detail.is_none(),
                detail,
                extra: Map::new(),
            }
        })
        .collect()
}

fn named(error: &PlanOpError) -> Option<&TodoLabel> {
    use PlanOpError as E;
    match error {
        E::IllegalStep { label, .. }
        | E::UnknownState { label, .. }
        | E::RetriesExhausted { label, .. }
        | E::AttemptsExhausted { label }
        | E::EphemeralTerminal { label, .. }
        | E::MissingDeclaredOutput { label, .. }
        | E::UnresolvedOutput { label, .. }
        | E::UnusableSchema { label, .. }
        | E::OutputMismatch { label, .. }
        | E::NeedsReconciliation { label, .. }
        | E::StartWithoutSpawn { label }
        | E::SubplanUndecided { label }
        | E::NotReconcilable { label }
        | E::Stale { label, .. }
        | E::AcceptanceUnavailable { label }
        | E::PhaseMissing { label, .. }
        | E::MergeFailed { label, .. }
        | E::NoVerifiedCompletion { label }
        | E::UnservedOutput { label, .. }
        | E::UnservedSchema { label, .. }
        | E::OutputRequired { label }
        | E::Contract { label, .. }
        | E::Verification { label, .. }
        | E::WrongAttempt { label, .. }
        | E::NotRunningBy { label, .. } => Some(label),
        _ => None,
    }
}

/// The state an op asks its row to reach; a `set` row names its own, pending when it names none.
fn wanted(args: &Map<String, Value>, label: &TodoLabel) -> TodoStateName {
    let word = match args.get("op").and_then(Value::as_str).unwrap_or("set") {
        "set" => row(args, label)
            .and_then(|row| row.get("state")?.as_str())
            .unwrap_or("pending"),
        "start" => "running",
        "block" => "blocked",
        "fail" => "failed",
        "drop" => "dropped",
        "retry" | "unblock" => "pending",
        other => other,
    };
    match word {
        "dropped" => TodoStateName::Abandoned,
        word => serde_json::from_value(Value::String(word.to_owned()))
            .unwrap_or_else(|_| TodoStateName::Other(word.to_owned())),
    }
}

fn row<'a>(args: &'a Map<String, Value>, label: &TodoLabel) -> Option<&'a Map<String, Value>> {
    (args.get("todos")?.as_array()?.iter())
        .filter_map(Value::as_object)
        .find(|row| row.get("label").and_then(Value::as_str) == Some(label.as_str()))
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn place(plan: &Plan, label: &TodoLabel) -> Option<u32> {
    let at = plan.todos.iter().position(|todo| &todo.label == label)?;
    Some(count(at.saturating_add(1)))
}

/// The record of one call: `before` is the plan the call met, `None` when none was open.
pub(super) fn call(
    engine: &PlanEngine,
    args: &Map<String, Value>,
    before: Option<&Plan>,
    after: &Plan,
    tried: Vec<Tried>,
) -> PlanCall {
    let args = super::natural::unstring_todos(args);
    let before = before.filter(|plan| plan.id == after.id);
    let kept: Vec<Todo> = (after.todos.iter())
        .filter(|todo| todo.state != TodoState::Abandoned)
        .cloned()
        .collect();
    let progress = progress(&kept);
    let of = count(
        after
            .todos
            .len()
            .max(before.map_or(0, |plan| plan.todos.len())),
    );
    let labels = |plan: &Plan| {
        let mut labels: Vec<TodoLabel> = plan.todos.iter().map(|t| t.label.clone()).collect();
        labels.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        labels
    };
    let listed = before.is_none_or(|before| labels(before) != labels(after));
    let mut changes: Vec<Change> = Vec::new();
    for (at, todo) in after.todos.iter().enumerate() {
        let was = before.and_then(|plan| plan.todo(&todo.label));
        let from = was.map(|was| TodoStateName::of(&was.state));
        let to = TodoStateName::of(&todo.state);
        if from.as_ref() == Some(&to) {
            continue;
        }
        let mut change = change(&todo.label, count(at.saturating_add(1)), of, from, to);
        describe(&mut change, engine, after, todo, was, &args);
        changes.push(change);
    }
    let gone = before.map(|plan| plan.todos.iter()).into_iter().flatten();
    for (at, todo) in gone.enumerate() {
        if after.todo(&todo.label).is_none() {
            let from = Some(TodoStateName::of(&todo.state));
            let at = count(at.saturating_add(1));
            let mut change = change(&todo.label, at, of, from, TodoStateName::Abandoned);
            change.note = reason(&args, &todo.label);
            changes.push(change);
        }
    }
    for tried in tried {
        let Some((at, todo)) = (place(after, &tried.label)).zip(after.todo(&tried.label)) else {
            continue;
        };
        let state = TodoStateName::of(&todo.state);
        let mut refusal = tried.refusal;
        refusal.after = tried.after.and_then(|label| place(after, &label));
        let mut change = change(&tried.label, at, of, Some(state.clone()), state);
        change.refused = Some(refusal);
        changes.push(change);
    }
    changes.sort_by_key(|change| change.at);
    PlanCall {
        plan: after.id.clone(),
        goal: before.is_none().then(|| after.goal.as_str().to_owned()),
        done: count(progress.done),
        total: count(progress.total),
        steps: match listed {
            true => after.todos.iter().map(|todo| step(after, todo)).collect(),
            false => Vec::new(),
        },
        changes,
        extra: Map::new(),
    }
}

fn change(
    label: &TodoLabel,
    at: u32,
    of: u32,
    from: Option<TodoStateName>,
    to: TodoStateName,
) -> Change {
    Change {
        label: label.clone(),
        at,
        of,
        from,
        to,
        refused: None,
        asks: false,
        note: None,
        options: Vec::new(),
        picked: None,
        checks: None,
        extra: Map::new(),
    }
}

/// The question, cause, reason, reply and check count a moved row carries.
fn describe(
    change: &mut Change,
    engine: &PlanEngine,
    plan: &Plan,
    todo: &Todo,
    was: Option<&Todo>,
    args: &Map<String, Value>,
) {
    match &todo.state {
        TodoState::Blocked { on, note } => {
            change.asks = *on == BlockedOn::User;
            change.note = Some(note.clone());
            if change.asks {
                let asked = todo.ask.iter().flat_map(|ask| ask.options.iter());
                change.options = asked.map(|option| option.label.clone()).collect();
            }
        }
        TodoState::Failed { cause, .. } => change.note = Some(cause.clone()),
        TodoState::Abandoned => change.note = reason(args, &todo.label),
        TodoState::Done {
            resolution: Some(Resolution::VerifiedDone),
            ..
        } if todo.contract.is_some() => change.checks = passed(engine, plan, todo),
        _ => {}
    }
    let asked = was.is_some_and(|was| {
        matches!(
            was.state,
            TodoState::Blocked {
                on: BlockedOn::User,
                ..
            }
        )
    });
    if asked {
        let pick = todo.ask.as_ref().and_then(|ask| ask.picked());
        change.picked = pick.map(|option| option.label.clone());
    }
}

/// The reason a `set` row that dropped its todo gave in its `note` or `cause`, or a supersede's.
fn reason(args: &Map<String, Value>, label: &TodoLabel) -> Option<String> {
    let row = row(args, label);
    let said = row.and_then(|row| row.get("note").or_else(|| row.get("cause")));
    Some(said.or_else(|| args.get("reason"))?.as_str()?.to_owned())
}

/// The contract items the passing verdict of the todo's current attempt passed.
fn passed(engine: &PlanEngine, plan: &Plan, todo: &Todo) -> Option<u32> {
    let reduced = super::cache::reduced(&engine.store().journal(&plan.id), &plan.id).ok()?;
    let verdict = (reduced.state.verifications.values())
        .filter(|seen| seen.settled && seen.plan == plan.id && seen.label == todo.label)
        .filter_map(|seen| seen.verdict.as_ref())
        .rfind(|verdict| verdict.token.attempt == todo.attempt)?;
    let passed = verdict
        .items
        .iter()
        .filter(|item| item.verdict == ItemVerdict::Pass);
    Some(count(passed.count()))
}

fn step(plan: &Plan, todo: &Todo) -> Step {
    Step {
        label: todo.label.clone(),
        state: TodoStateName::of(&todo.state),
        after: todo
            .after
            .iter()
            .filter_map(|label| place(plan, label))
            .collect(),
        at: 0,
        extra: Map::new(),
    }
}
