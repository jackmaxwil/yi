//! What one `plan` call changed, as its result's details carry it under [`KEY`], and the words
//! a person reads for it. The runtime writes it; the terminal UI and the desktop draw from it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::plan::contract::ItemId;
use crate::plan::doc::{PlanId, TodoLabel, TodoStateName};

/// The details key a `plan` result carries its [`PlanCall`] under.
pub const KEY: &str = "plan";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanCall {
    pub plan: PlanId,
    /// The plan's one-line goal, on the call that opened it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Rows that reached done, of the `total` rows not dropped.
    pub done: u32,
    pub total: u32,
    /// Every row in order, on a call that made the plan or changed which rows it holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub label: TodoLabel,
    pub state: TodoStateName,
    /// The places, counted from one, of the rows this one waits on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    /// The row's steady number, filled by [`Places::settle`]; the engine writes none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at: u32,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub label: TodoLabel,
    /// Counted from one; a dropped row keeps the place it had.
    pub at: u32,
    pub of: u32,
    /// Absent on a row this call added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<TodoStateName>,
    /// Where the row stands after the call: `from` again when the move was refused.
    pub to: TodoStateName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refusal>,
    /// A blocked row waits on the user's reply, not on a child, a clock or another row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks: bool,
    /// The question asked, the reason it was dropped, or the cause it failed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<TodoLabel>,
    /// The option the user's reply picked, on the call that took the reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<TodoLabel>,
    /// How many contract items passed, on a done the contract verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    /// The state the call asked the row to reach.
    pub wanted: TodoStateName,
    pub kind: RefusalKind,
    /// The engine's own sentence, shown as it is for a kind with no plain words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
    /// The place of the row it waits on, for [`RefusalKind::WaitsOn`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u32>,
    /// That row's label, so a reader can give it the number it has kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<TodoLabel>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalKind {
    /// A contract item failed, abstained or asked.
    CheckFailed,
    /// The contract or a criterion it names changed after the row started.
    ChecksChanged,
    /// A row it comes after has not finished.
    WaitsOn,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: ItemId,
    pub passed: bool,
    /// What a check that did not pass said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// How a change reads. Declared in the order a card lists them: what needs the reader first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    Asks,
    Refused,
    Failed,
    Dropped,
    Waits,
    Started,
    Finished,
    Added,
    Reopened,
    Same,
}

impl Standing {
    /// A filled chip names it; every other change is a quiet word.
    pub fn loud(self) -> bool {
        matches!(self, Self::Asks | Self::Refused | Self::Failed)
    }
}

impl PlanCall {
    /// Reads a tool result's details; `None` for a result that carries no plan record.
    pub fn read(details: &Value) -> Option<Self> {
        serde_json::from_value(details.get(KEY)?.clone()).ok()
    }

    /// The call made the plan, or changed which rows it holds, so the whole list is worth a look.
    pub fn listed(&self) -> bool {
        !self.steps.is_empty()
    }
}

impl Change {
    pub fn standing(&self) -> Standing {
        use TodoStateName as To;
        match (&self.refused, &self.from, &self.to) {
            (Some(_), _, _) => Standing::Refused,
            (None, _, To::Blocked) if self.asks => Standing::Asks,
            (None, _, To::Blocked) => Standing::Waits,
            (None, _, To::Failed) => Standing::Failed,
            (None, _, To::Abandoned) => Standing::Dropped,
            (None, from, to) if from.as_ref() == Some(to) => Standing::Same,
            (None, _, To::Running) => Standing::Started,
            (None, _, To::Done) => Standing::Finished,
            (None, None, _) => Standing::Added,
            (None, Some(_), _) => Standing::Reopened,
        }
    }

    /// The one or two words a row opens with.
    pub fn verb(&self) -> &'static str {
        match (self.standing(), self.refused.as_ref().map(|no| &no.wanted)) {
            (Standing::Refused, Some(TodoStateName::Done)) => "Not finished",
            (Standing::Refused, Some(TodoStateName::Running)) => "Can't start",
            (Standing::Refused, _) => "Not changed",
            (Standing::Asks, _) => "Needs you",
            (Standing::Waits, _) => "Waiting",
            (Standing::Failed, _) => "Failed",
            (Standing::Dropped, _) => "Dropped",
            (Standing::Started, _) => "Started",
            (Standing::Finished, _) => "Finished",
            (Standing::Added, _) => "Added",
            (Standing::Reopened, _) => "Back to do",
            (Standing::Same, _) => "No change",
        }
    }
}

/// Incident: a command check that printed nothing says `exit 1: `, which read "exit 1:." on screen.
fn tidy(detail: &str) -> &str {
    detail.trim().trim_end_matches(['.', ':', ' '])
}

fn quoted(ids: &[&str]) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("“{id}”")).collect();
    match ids.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

impl Refusal {
    /// Why the move did not land, in a sentence a person reads without the plan's vocabulary.
    pub fn sentence(&self) -> String {
        match &self.kind {
            RefusalKind::ChecksChanged => "Its checks were edited after it started. Start the \
                                           step again to use the new checks."
                .to_owned(),
            RefusalKind::WaitsOn => match self.after {
                Some(place) => format!("Step {place} has to finish first."),
                None => "An earlier step has to finish first.".to_owned(),
            },
            RefusalKind::CheckFailed => {
                let mut said: Vec<String> = (self.checks.iter())
                    .filter(|check| !check.passed)
                    .map(|check| match check.detail.as_deref().map(tidy) {
                        Some(detail) if !detail.is_empty() => {
                            format!("Check “{}” failed: {detail}.", check.id)
                        }
                        _ => format!("Check “{}” failed.", check.id),
                    })
                    .collect();
                let passed: Vec<&str> = (self.checks.iter())
                    .filter(|check| check.passed)
                    .map(|check| check.id.as_str())
                    .collect();
                if !passed.is_empty() {
                    said.push(format!("{} passed.", quoted(&passed)));
                }
                match said.is_empty() {
                    true => self.detail.clone(),
                    false => said.join(" "),
                }
            }
            RefusalKind::Other(_) => self.detail.clone(),
        }
    }

    /// Two refusals a run of calls folds into one: the same move refused for the same reason.
    pub fn same_as(&self, other: &Self) -> bool {
        self.wanted == other.wanted && self.kind == other.kind
    }
}

/// The number each row of one plan had when it was first listed; another plan starts over.
/// Incident: a `set` moves the rows it names to the top, so one step read 1 of 5, then 2 of 5.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    plan: Option<PlanId>,
    seen: Vec<TodoLabel>,
}

impl Places {
    pub fn of(&self, label: &TodoLabel) -> Option<u32> {
        let at = self.seen.iter().position(|seen| seen == label)?;
        u32::try_from(at.saturating_add(1)).ok()
    }

    /// Learns the rows a call lists and renumbers the call by them; a call read before any list
    /// of its plan was seen keeps the engine's own numbers.
    pub fn settle(&mut self, call: &mut PlanCall) {
        if self.plan.as_ref() != Some(&call.plan) {
            *self = Self {
                plan: Some(call.plan.clone()),
                seen: Vec::new(),
            };
        }
        for step in &call.steps {
            if self.of(&step.label).is_none() {
                self.seen.push(step.label.clone());
            }
        }
        if self.seen.is_empty() {
            return;
        }
        let of = u32::try_from(self.seen.len()).unwrap_or(u32::MAX);
        let engine: Vec<TodoLabel> = call.steps.iter().map(|step| step.label.clone()).collect();
        let kept = |place: &u32| {
            let at = usize::try_from(place.checked_sub(1)?).ok()?;
            self.of(engine.get(at)?)
        };
        for step in &mut call.steps {
            step.at = self.of(&step.label).unwrap_or(0);
            step.after = step.after.iter().filter_map(kept).collect();
            step.after.sort_unstable();
        }
        call.steps.sort_by_key(|step| step.at);
        for change in &mut call.changes {
            if let Some(at) = self.of(&change.label) {
                (change.at, change.of) = (at, of);
            }
            if let Some(refusal) = &mut change.refused {
                let waits = refusal.waits.as_ref().and_then(|label| self.of(label));
                refusal.after = waits.or(refusal.after);
            }
        }
        call.changes.sort_by_key(|change| change.at);
    }
}
