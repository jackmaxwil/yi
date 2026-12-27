//! What a `spec` call shows a person, as [`SpecCall`]: the rows of the spec as the run left
//! them, and why it was turned down in words that need none of the tool's vocabulary.

use yi_types::spec::{
    ArtifactRefused, FreezeFact, FreezeRefusal, Kind, NotRun, Outcome, ReqId, Run, RunKind, Spec,
    Status,
};
use yi_types::spec_row::{SpecCall, SpecRow};

/// Every row as `run` read it. The baseline's red is what the work has yet to do, not a failure.
pub fn call(spec: &Spec, run: Option<&Run>) -> SpecCall {
    let made = run.is_some_and(|run| run.kind == RunKind::Baseline);
    let row = |requirement: &yi_types::spec::Requirement| {
        let id = &requirement.id;
        let metric = requirement.kind == Kind::Metric;
        let status = run.map(|run| run.status(id));
        let status = status.filter(|status| match status {
            Status::Green => !metric,
            Status::Red => !metric && !made,
            // No line of the check names it: unread, not failed.
            Status::Missing => false,
        });
        let found = run
            .filter(|_| status == Some(Status::Red))
            .and_then(|run| run.diag(id));
        let number = found.is_none() && metric;
        let number = number.then(|| metrics(run)).flatten();
        let said = || found.or_else(|| run?.said(id)).map(str::to_owned);
        SpecRow {
            id: id.clone(),
            text: requirement
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            check: number.or_else(said),
            status,
            metric,
            extra: serde_json::Map::new(),
        }
    };
    let stopped = run.and_then(|run| match &run.outcome {
        Outcome::NotRun(cause) => Some(stopped(cause)),
        Outcome::Ran { .. } => None,
    });
    let note = run.and_then(|run| match run.outcome {
        Outcome::Ran { unbound: 1, .. } => Some("1 line of the check names no request".to_owned()),
        Outcome::Ran {
            unbound: n @ 2.., ..
        } => Some(format!("{n} lines of the check name no request")),
        Outcome::Ran { .. } | Outcome::NotRun(_) => None,
    });
    SpecCall {
        rows: spec.draft().requirements.iter().map(row).collect(),
        trouble: stopped.into_iter().collect(),
        note,
        ..SpecCall::default()
    }
}

pub fn refused(refusal: &FreezeRefusal) -> SpecCall {
    SpecCall {
        trouble: refusal.facts.iter().map(fact).collect(),
        ..SpecCall::default()
    }
}

fn metrics(run: Option<&Run>) -> Option<String> {
    let Outcome::Ran { metrics, .. } = &run?.outcome else {
        return None;
    };
    let said = metrics
        .iter()
        .map(|(name, value)| format!("{name} {}", value.get()));
    let said: Vec<String> = said.collect();
    (!said.is_empty()).then(|| said.join(", "))
}

fn stopped(cause: &NotRun) -> String {
    match cause {
        NotRun::Spawn { error } => format!("The check could not start: {error}"),
        NotRun::Timeout { after } => format!("The check ran past {}s", after.as_secs()),
        NotRun::NoTap => "The check printed no results".to_owned(),
    }
}

fn fact(fact: &FreezeFact) -> String {
    let ids = |ids: &[ReqId]| {
        let ids: Vec<&str> = ids.iter().map(ReqId::as_str).collect();
        ids.join(", ")
    };
    match fact {
        FreezeFact::GreenAtBaseline { ids: held } => {
            format!("Passes before any work: {}", ids(held))
        }
        FreezeFact::RedAtBaseline { ids: held } => format!("Fails before any work: {}", ids(held)),
        FreezeFact::Uncovered { ids: held } => format!("Never checked: {}", ids(held)),
        FreezeFact::NoF2p => "Nothing in it asks for a change".to_owned(),
        FreezeFact::MetricWithoutValue { ids: held } => format!("No number for {}", ids(held)),
        FreezeFact::Fewer { held, enumerated } => format!("Holds {held} of {enumerated} requests"),
        FreezeFact::DidNotRun { cause } => stopped(cause),
        FreezeFact::Artifact { raw, why } => match why {
            ArtifactRefused::Empty => "A file it names is blank".to_owned(),
            ArtifactRefused::Outside => format!("{raw} is outside the project folder"),
            ArtifactRefused::Root | ArtifactRefused::CwdOrAncestor | ArtifactRefused::Home => {
                format!("{raw} is a whole folder, not a file to make")
            }
            ArtifactRefused::TooLarge { .. } => format!("{raw} is too large to copy"),
        },
    }
}
