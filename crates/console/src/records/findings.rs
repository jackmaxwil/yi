//! What a session has open to check: its todos, the goal's discoveries, and claims of done work that
//! no todo carries.

use yi_types::goal::{Goal, GoalStatus};
use yi_types::plan::contract::Resolution;
use yi_types::plan::doc::{Todo, TodoState};
use yi_types::todo::{Claim, RowCheck, TodoList};
use yi_types::url::Scheme;

use super::{Row, Tone, clean};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Met,
    Failing,
    /// Not run yet.
    Pending,
}

struct Finding<'a> {
    id: String,
    title: &'a str,
    severity: &'static str,
    place: String,
    owner: Option<String>,
    evidence: Option<&'a str>,
    checks: Vec<(String, Mark)>,
}

/// The session's findings, todos first, as the desktop app reads them from the same records.
pub(crate) fn rows(
    todos: Option<&TodoList>,
    goal: Option<&Goal>,
    claims: &[Claim],
    folder: &str,
) -> Vec<Row> {
    let mut found = Vec::new();
    let mut stack: Vec<&Todo> = (todos.iter())
        .flat_map(|list| list.phases.iter().flat_map(|phase| &phase.items))
        .rev()
        .collect();
    let mut named = Vec::new();
    while let Some(todo) = stack.pop() {
        stack.extend(todo.children.iter().rev());
        // A dropped todo is no finding, and a claim under its name is an orphan's.
        if todo.state != TodoState::Abandoned {
            named.push(todo.label.as_str());
            found.push(of_todo(todo, claims, folder));
        }
    }
    let orphans = claims
        .iter()
        .filter(|claim| !named.contains(&claim.label.as_str()));
    found.extend(orphans.map(|claim| Finding {
        id: format!("claim/{}", claim.label),
        title: &claim.label,
        severity: "low",
        place: folder.to_owned(),
        owner: None,
        evidence: claim.observed.as_deref(),
        checks: vec![quoted(claim)],
    }));
    for each in goal.iter().flat_map(|goal| &goal.discoveries) {
        found.push(Finding {
            id: format!("discovery/{}", each.fingerprint),
            title: &each.text,
            severity: match each.violates_check_of {
                Some(_) => "high",
                None => "med",
            },
            place: folder.to_owned(),
            owner: None,
            evidence: None,
            checks: goal.and_then(of_goal).into_iter().collect(),
        });
    }
    found.into_iter().map(Finding::row).collect()
}

fn of_todo<'a>(todo: &'a Todo, claims: &'a [Claim], folder: &str) -> Finding<'a> {
    let label = todo.label.as_str();
    let mut checks = Vec::new();
    if let Some(check) = RowCheck::of(todo) {
        let mark = match (check.last.is_green(), check.last.digest()) {
            (true, _) => Mark::Met,
            (false, Some(_)) => Mark::Failing,
            (false, None) => Mark::Pending,
        };
        checks.push((check.command, mark));
    }
    let (mut owner, mut place) = (None, None);
    match &todo.state {
        TodoState::Running { by } => owner = Some(by.as_str().to_owned()),
        TodoState::Failed { cause, .. } => checks.push((cause.clone(), Mark::Failing)),
        TodoState::Done { output, resolution } => {
            if let Some(said) = todo.evidence.as_ref().filter(|_| checks.is_empty()) {
                let mark = match resolution {
                    Some(Resolution::VerifiedDone) => Mark::Met,
                    Some(_) | None => Mark::Pending,
                };
                checks.push((said.clone(), mark));
            }
            let file = output.as_ref().filter(|url| url.scheme() == &Scheme::Local);
            place = file.map(|url| url.path().to_owned());
        }
        TodoState::Pending
        | TodoState::Blocked { .. }
        | TodoState::Abandoned
        | TodoState::Other(_) => {}
    }
    let claim = claims.iter().find(|claim| claim.label == label);
    checks.extend(claim.map(quoted));
    let failing = checks.iter().any(|(_, mark)| *mark == Mark::Failing);
    Finding {
        id: format!("todo/{}", todo.id.as_ref().map_or(label, |id| id.as_str())),
        title: label,
        severity: if failing { "high" } else { "low" },
        place: place.unwrap_or_else(|| folder.to_owned()),
        owner,
        evidence: claim.and_then(|claim| claim.observed.as_deref()),
        checks,
    }
}

/// A claim is met when the session holds the call it quotes.
fn quoted(claim: &Claim) -> (String, Mark) {
    let mark = match claim.observed {
        Some(_) => Mark::Met,
        None => Mark::Pending,
    };
    let text = "the session holds the call the evidence quotes".to_owned();
    (text, mark)
}

fn of_goal(goal: &Goal) -> Option<(String, Mark)> {
    let mark = match (&goal.check_failure, &goal.status) {
        (Some(_), _) => Mark::Failing,
        (None, GoalStatus::Complete) => Mark::Met,
        (None, _) => Mark::Pending,
    };
    Some((goal.check.clone()?, mark))
}

impl Mark {
    fn word(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::Failing => "failing",
            Self::Pending => "not run",
        }
    }
}

impl Finding<'_> {
    fn row(self) -> Row {
        let worst = [Mark::Failing, Mark::Pending, Mark::Met]
            .into_iter()
            .find(|mark| self.checks.iter().any(|(_, each)| each == mark));
        let mut more = vec![format!("where: {}", clean(&self.place))];
        more.extend(self.owner.map(|owner| format!("who has it: {owner}")));
        more.extend((self.evidence).map(|call| format!("evidence: the tool call {}", clean(call))));
        let checks = self.checks.iter();
        more.extend(checks.map(|(text, mark)| format!("check: {} ({})", clean(text), mark.word())));
        if self.checks.is_empty() {
            more.push("check: none".to_owned());
        }
        Row {
            id: self.id,
            depth: 0,
            lead: self.severity.to_owned(),
            text: clean(self.title),
            tail: worst.map_or("no check", Mark::word).to_owned(),
            tone: match (worst, self.severity) {
                (Some(Mark::Failing), _) | (_, "high") => Tone::Bad,
                (_, "med") => Tone::Warn,
                (Some(Mark::Met), _) => Tone::Good,
                _ => Tone::Plain,
            },
            words: Some(format!("severity: {}\n{}", self.severity, more.join("\n"))),
            more,
        }
    }
}
