//! The plan tree's rows as the terminal's `/plantree` flattens the ledger: the plan's head, then
//! a row a todo with its mark and what holds it, its `after` edges, children and subplans.

use yd_core::reduce::threads::{Check, Plan, PlanTier, StatusMark};
use yd_core::reduce::todos::{BlockedOn, Todo, TodoLabel, TodoState, TodoStateName};

use super::{Ink, Line};

/// The terminal's title line for the plan: its id, version and how its todos stand.
pub(super) fn summary(plan: &Plan) -> String {
    let count = |name| {
        let named = plan
            .todos
            .iter()
            .filter(|todo| TodoStateName::of(&todo.state) == name);
        named.count()
    };
    let mut line = format!(
        "plan {} v{} touched {}: {} ready, {} running, {} blocked, {} done of {}",
        plan.id,
        plan.version.0,
        plan.touched.0,
        plan.ready().len(),
        count(TodoStateName::Running),
        count(TodoStateName::Blocked),
        count(TodoStateName::Done),
        plan.todos.len()
    );
    for (name, word) in [
        (TodoStateName::Failed, "failed"),
        (TodoStateName::Abandoned, "abandoned"),
    ] {
        let n = count(name);
        if n > 0 {
            line.push_str(&format!(", {n} {word}"));
        }
    }
    line
}

pub(super) fn lines(plan: &Plan, subplans: &[Plan], depth: usize, out: &mut Vec<Line>) {
    let head = format!(
        "{} v{} · {} · {}",
        plan.id, plan.version.0, plan.goal, plan.state
    );
    let id = plan.id.to_string();
    out.push(Line::new(id.clone(), depth, true, id).cell(head, Ink::Head));
    let ready: Vec<&TodoLabel> = plan.ready().into_iter().map(|todo| &todo.label).collect();
    let todos = live(&plan.todos);
    let last = todos.len().saturating_sub(1);
    let inner = depth.saturating_add(1);
    let under = depth.saturating_add(2);
    for (n, todo) in todos.into_iter().enumerate() {
        let label = todo.label.to_string();
        let id = format!("{}/{label}", plan.id);
        let find = format!("{label} {}", plan.id);
        let (glyph, ink) = mark(&todo.state);
        let name = if ready.contains(&&todo.label) {
            Ink::Accent
        } else {
            Ink::Fg
        };
        let mut line = Line::new(id.clone(), inner, n == last, find.clone())
            .cell(format!("{glyph} "), ink)
            .cell(label, name);
        let said = detail(todo);
        if !said.is_empty() {
            line = line.cell(format!("  {said}"), Ink::Dim);
        }
        out.push(line);
        if !todo.after.is_empty() {
            let after: Vec<&str> = todo.after.iter().map(TodoLabel::as_str).collect();
            let words = format!("after: {}", after.join(", "));
            let edge = Line::new(format!("{id}/after"), under, true, find.clone());
            out.push(edge.cell(words, Ink::Faint));
        }
        children(todo, &id, under, &find, out);
        for sub in subplans
            .iter()
            .filter(|sub| owned_by(sub, plan, &todo.label))
        {
            lines(sub, &[], under, out);
        }
    }
}

fn live(todos: &[Todo]) -> Vec<&Todo> {
    (todos.iter())
        .filter(|todo| !matches!(todo.state, TodoState::Abandoned))
        .collect()
}

fn children(todo: &Todo, id: &str, depth: usize, find: &str, out: &mut Vec<Line>) {
    let kids = live(&todo.children);
    let last = kids.len().saturating_sub(1);
    for (n, child) in kids.into_iter().enumerate() {
        let label = child.label.to_string();
        let (glyph, ink) = mark(&child.state);
        let id = format!("{id}/{label}");
        let line = Line::new(id.clone(), depth, n == last, format!("{label} {find}"));
        out.push(line.cell(format!("{glyph} "), ink).cell(label, Ink::Fg));
        children(child, &id, depth.saturating_add(1), find, out);
    }
}

/// A state's mark and ink, as the terminal draws them; a struck todo is faint here.
fn mark(state: &TodoState) -> (String, Ink) {
    let (glyph, ink) = match state {
        TodoState::Pending => ('☐', Ink::Faint),
        TodoState::Running { .. } => ('◆', Ink::Accent),
        TodoState::Blocked { .. } => ('☐', Ink::Warn),
        TodoState::Done { .. } => ('☑', Ink::Ok),
        TodoState::Failed { .. } => (StatusMark::Failed.symbol(), Ink::Bad),
        TodoState::Abandoned => ('☐', Ink::Faint),
        TodoState::Other(_) => (StatusMark::Unknown.symbol(), Ink::Faint),
    };
    (glyph.to_string(), ink)
}

fn held_by(on: &BlockedOn) -> String {
    match on {
        BlockedOn::Child(agent) => format!("child {agent}"),
        BlockedOn::User => "user".to_owned(),
        BlockedOn::External { .. } => "external".to_owned(),
        BlockedOn::Channel { address, .. } => address.clone(),
        BlockedOn::Watch(_) => "watch".to_owned(),
        BlockedOn::Other(tag) => tag.clone(),
    }
}

/// Who runs a todo, what holds it, what it made or why it failed, and who it was handed to.
fn detail(todo: &Todo) -> String {
    let mut parts: Vec<String> = Vec::new();
    match &todo.state {
        TodoState::Pending | TodoState::Abandoned => {}
        TodoState::Running { by } => parts.push(format!("by {by}")),
        TodoState::Blocked { on, note } => {
            parts.push(held_by(on));
            parts.extend((!note.is_empty()).then(|| note.clone()));
        }
        TodoState::Done { output, .. } => parts.extend(output.iter().map(ToString::to_string)),
        TodoState::Failed { cause, last } => {
            parts.push(cause.clone());
            parts.extend(last.iter().map(|url| format!("last: {url}")));
        }
        TodoState::Other(tag) => parts.push(tag.clone()),
    }
    if let Some(delegation) = &todo.delegation {
        let role = delegation.spec.role.as_deref().unwrap_or("child");
        parts.push(format!("→ {role}"));
        let (Check::Command(accept) | Check::Stated(accept) | Check::Other(accept)) =
            &delegation.accept;
        parts.push(accept.clone());
    }
    parts.join(" · ")
}

fn owned_by(sub: &Plan, plan: &Plan, todo: &TodoLabel) -> bool {
    match &sub.tier {
        PlanTier::Sub { parent } => parent.plan == plan.id && &parent.todo == todo,
        PlanTier::Root | PlanTier::Other { .. } => false,
    }
}
