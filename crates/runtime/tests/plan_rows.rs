//! The typed record every `plan` result carries in `details.plan`: what the call changed, row by
//! row, so the terminal UI and the desktop draw it without parsing the text the model reads.

use std::error::Error;
use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::plan::ops::{Actor, PlanEngine};
use yi_runtime::plan::store::PlanStore;
use yi_runtime::plan::tool::PlanTool;
use yi_runtime::plan::verify::Verifier;
use yi_tools::{Tool, ToolContext, ToolOutput};
use yi_types::plan::doc::{TodoLabel, TodoStateName as S};
use yi_types::plan_row::{Change, PlanCall, RefusalKind};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

struct Rig {
    temp: Scratch,
    tool: PlanTool,
    words: yi_session::SharedSession,
}

fn rig(name: &str) -> Result<Rig, Box<dyn Error>> {
    let temp = Scratch::new(name)?;
    let words = crate::todo_mirror::memory_store();
    let heard = Arc::clone(&words);
    let engine = PlanEngine::new(
        PlanStore::open(temp.join("plans"))?,
        Arc::new(yi_runtime::plan::authority::Unhosted),
    )
    .with_cwd(temp.to_path_buf())
    .with_verifier(Verifier::new(20_000))
    .with_owner_words(Arc::new(move || Some(Arc::clone(&heard))));
    let tool = PlanTool::new(Arc::new(engine), Actor::Owner);
    Ok(Rig { temp, tool, words })
}

impl Rig {
    fn call(&self, args: Value) -> Result<(ToolOutput, PlanCall), Box<dyn Error>> {
        let Value::Object(args) = args else {
            return Err("args is not an object".into());
        };
        let output = self
            .tool
            .execute(args, &ToolContext::new(self.temp.to_path_buf()));
        let call = PlanCall::read(&output.result.details)
            .ok_or_else(|| format!("no plan record in {}", output.result.details))?;
        Ok((output, call))
    }

    fn say(&self, text: &str) -> TestResult {
        let message = yi_runtime::session::user_input(text);
        Ok(yi_session::lock_session(&self.words)
            .append_message("main", message)
            .map(drop)?)
    }
}

fn text(output: &ToolOutput) -> String {
    output
        .result
        .content
        .iter()
        .filter_map(|content| match content {
            yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn contract(ids: [&str; 2], commands: [&str; 2]) -> Value {
    let items: Vec<Value> = ids
        .iter()
        .zip(commands)
        .map(|(id, cmd)| json!({"id": id, "critical": true, "weight": 1, "decider": {"cmd": cmd}}))
        .collect();
    json!({"class": "inline", "items": items})
}

/// Five rows with edges, the first under a contract whose `built` check fails until the file
/// exists; `announce` waits on nothing.
fn opened(rig: &Rig) -> Result<PlanCall, Box<dyn Error>> {
    rig.say("plan the release")?;
    let build = contract(["built", "always"], ["test -f built", "true"]);
    let (_, call) = rig.call(json!({"op": "set", "goal": "ship the release", "todos": [
        {"label": "build", "contract": build},
        {"label": "test", "after": ["build"]},
        {"label": "docs", "after": ["build"]},
        {"label": "tag", "after": ["test", "docs"]},
        {"label": "announce"}
    ]}))?;
    Ok(call)
}

fn only(call: &PlanCall) -> Result<&Change, Box<dyn Error>> {
    match call.changes.as_slice() {
        [one] => Ok(one),
        _ => Err(format!("one change expected: {}", serde_json::to_string(call)?).into()),
    }
}

fn row(label: &str, state: &str) -> Value {
    json!({"op": "set", "todos": [{"label": label, "state": state}]})
}

#[test]
fn opening_a_plan_lists_every_step_with_its_edges_and_adds_each_row() -> TestResult {
    let rig = rig("yi-plan-rows-open")?;
    let call = opened(&rig)?;
    assert_eq!(call.goal.as_deref(), Some("ship the release"));
    assert_eq!((call.done, call.total), (0, 5));
    let steps: Vec<(&str, Vec<u32>)> = (call.steps.iter())
        .map(|step| (step.label.as_str(), step.after.clone()))
        .collect();
    assert_eq!(
        steps,
        [
            ("build", vec![]),
            ("test", vec![1]),
            ("docs", vec![1]),
            ("tag", vec![2, 3]),
            ("announce", vec![])
        ]
    );
    for (at, change) in call.changes.iter().enumerate() {
        assert_eq!((change.at, change.of), (u32::try_from(at)? + 1, 5));
        assert_eq!((change.from.as_ref(), &change.to), (None, &S::Pending));
        assert_eq!(change.verb(), "Added");
    }
    assert_eq!(call.changes.len(), 5);
    let (_, started) = rig.call(row("announce", "running"))?;
    let change = only(&started)?;
    assert_eq!(
        (change.from.as_ref(), &change.to),
        (Some(&S::Pending), &S::Running)
    );
    assert!(
        started.steps.is_empty() && started.goal.is_none(),
        "{started:?}"
    );
    Ok(())
}

#[test]
fn an_ask_names_its_options_and_the_reply_names_the_pick() -> TestResult {
    let rig = rig("yi-plan-rows-ask")?;
    opened(&rig)?;
    let (_, asked) = rig.call(
        json!({"op": "set", "todos": [{"label": "build", "state": "blocked",
        "note": "which target?", "options": [{"id": "mac", "label": "Mac only"},
        {"id": "linux", "label": "Linux only"}, {"id": "both", "label": "Both"}]}]}),
    )?;
    let change = only(&asked)?;
    assert!(change.asks, "{change:?}");
    assert_eq!(change.note.as_deref(), Some("which target?"));
    let options: Vec<&str> = change.options.iter().map(TodoLabel::as_str).collect();
    assert_eq!(options, ["Mac only", "Linux only", "Both"]);
    assert_eq!(change.verb(), "Needs you");
    rig.say("2")?;
    let (_, answered) = rig.call(row("build", "running"))?;
    let change = only(&answered)?;
    assert_eq!(
        (change.from.as_ref(), &change.to),
        (Some(&S::Blocked), &S::Running)
    );
    assert_eq!(
        change.picked.as_ref().map(TodoLabel::as_str),
        Some("Linux only")
    );
    Ok(())
}

#[test]
fn a_refused_done_carries_each_check_and_a_drifted_contract_says_its_checks_changed() -> TestResult
{
    let rig = rig("yi-plan-rows-done")?;
    opened(&rig)?;
    rig.call(row("build", "running"))?;
    let (output, refused) = rig.call(row("build", "done"))?;
    assert!(
        !output.is_error,
        "a refused row is a note, not a refused call"
    );
    let change = only(&refused)?;
    assert_eq!(
        (change.from.as_ref(), &change.to),
        (Some(&S::Running), &S::Running)
    );
    let refusal = change.refused.as_ref().ok_or("no refusal")?;
    assert_eq!(
        (&refusal.wanted, &refusal.kind),
        (&S::Done, &RefusalKind::CheckFailed)
    );
    let checks: Vec<(&str, bool)> = (refusal.checks.iter())
        .map(|check| (check.id.as_str(), check.passed))
        .collect();
    assert_eq!(checks, [("built", false), ("always", true)]);
    assert_eq!(change.verb(), "Not finished");
    let edited = contract(["built", "again"], ["test -f built", "true"]);
    let (_, drifted) = rig.call(json!({"op": "set", "todos": [
        {"label": "build", "state": "done", "contract": edited}]}))?;
    let refusal = only(&drifted)?.refused.as_ref().ok_or("no refusal")?;
    assert_eq!(
        (&refusal.wanted, &refusal.kind),
        (&S::Done, &RefusalKind::ChecksChanged)
    );
    Ok(())
}

#[test]
fn a_verified_done_counts_the_checks_that_passed() -> TestResult {
    let rig = rig("yi-plan-rows-pass")?;
    opened(&rig)?;
    rig.call(row("build", "running"))?;
    std::fs::write(rig.temp.join("built"), "")?;
    let (_, finished) = rig.call(row("build", "done"))?;
    let change = only(&finished)?;
    assert_eq!((change.to.clone(), change.checks), (S::Done, Some(2)));
    assert_eq!((finished.done, finished.total), (1, 5));
    let (_, plain) = rig.call(row("announce", "done"))?;
    assert_eq!(
        only(&plain)?.checks,
        None,
        "a row with no contract counts no checks"
    );
    Ok(())
}

#[test]
fn a_start_behind_an_unfinished_row_is_an_error_that_still_carries_the_record() -> TestResult {
    let rig = rig("yi-plan-rows-edge")?;
    opened(&rig)?;
    let (output, call) = rig.call(json!({"op": "start", "label": "tag"}))?;
    assert!(output.is_error, "{}", text(&output));
    let change = only(&call)?;
    let refusal = change.refused.as_ref().ok_or("no refusal")?;
    assert_eq!(
        (&refusal.wanted, &refusal.kind),
        (&S::Running, &RefusalKind::WaitsOn)
    );
    assert_eq!((change.at, refusal.after), (4, Some(2)));
    assert_eq!(refusal.sentence(), "Step 2 has to finish first.");
    Ok(())
}

#[test]
fn a_dropped_row_carries_its_reason_and_leaves_the_total() -> TestResult {
    let rig = rig("yi-plan-rows-drop")?;
    opened(&rig)?;
    let (_, dropped) = rig.call(json!({"op": "set", "todos": [
        {"label": "tag", "state": "dropped", "note": "no release this week"}]}))?;
    let change = only(&dropped)?;
    assert_eq!(
        (change.from.as_ref(), &change.to),
        (Some(&S::Pending), &S::Abandoned)
    );
    assert_eq!(change.note.as_deref(), Some("no release this week"));
    assert_eq!((dropped.total, change.of), (4, 5));
    Ok(())
}

#[test]
fn a_call_that_changes_nothing_still_carries_its_record() -> TestResult {
    let rig = rig("yi-plan-rows-view")?;
    opened(&rig)?;
    let (_, viewed) = rig.call(json!({"op": "view"}))?;
    assert!(
        viewed.changes.is_empty() && viewed.steps.is_empty(),
        "{viewed:?}"
    );
    assert_eq!(
        (viewed.plan.as_str(), viewed.total),
        ("ship-the-release", 5)
    );
    Ok(())
}

#[test]
fn a_superseded_row_leaves_as_dropped_at_the_place_it_had() -> TestResult {
    let rig = rig("yi-plan-rows-supersede")?;
    opened(&rig)?;
    let (_, call) = rig.call(json!({"op": "supersede", "reason": "smaller scope",
        "todos": [{"label": "build"}, {"label": "ship"}]}))?;
    let gone: Vec<(&str, u32, Option<&str>)> = (call.changes.iter())
        .filter(|change| change.to == S::Abandoned)
        .map(|change| (change.label.as_str(), change.at, change.note.as_deref()))
        .collect();
    let why = Some("smaller scope");
    assert_eq!(
        gone,
        [
            ("test", 2, why),
            ("docs", 3, why),
            ("tag", 4, why),
            ("announce", 5, why)
        ]
    );
    assert!(call.listed(), "the rows it holds changed: {call:?}");
    Ok(())
}
