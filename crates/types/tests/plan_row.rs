//! The words a plan call's rows open with and the sentence a refused move reads as; a screen
//! shows them as they are, so a wrong arm is a wrong word on the user's screen.
use std::error::Error;

use serde_json::{Map, Value, json};
use yi_types::plan::contract::ItemId;
use yi_types::plan::doc::{TodoLabel, TodoStateName as S};
use yi_types::plan_row::{Change, Check, PlanCall, Refusal, RefusalKind};

type TestResult = Result<(), Box<dyn Error>>;

fn change(from: Option<S>, to: S) -> Result<Change, Box<dyn Error>> {
    Ok(Change {
        label: TodoLabel::new("build")?,
        at: 1,
        of: 5,
        from,
        to,
        refused: None,
        asks: false,
        note: None,
        options: Vec::new(),
        picked: None,
        checks: None,
        extra: Map::new(),
    })
}

fn refusal(wanted: S, kind: RefusalKind, checks: Vec<Check>) -> Refusal {
    Refusal {
        wanted,
        kind,
        detail: "the engine's own sentence".to_owned(),
        checks,
        after: None,
        waits: None,
        extra: Map::new(),
    }
}

fn check(id: &str, detail: Option<&str>) -> Result<Check, Box<dyn Error>> {
    Ok(Check {
        id: ItemId::new(id)?,
        passed: detail.is_none(),
        detail: detail.map(str::to_owned),
        extra: Map::new(),
    })
}

#[test]
fn each_change_opens_with_the_word_for_what_it_did() -> TestResult {
    let refused = |wanted: S| -> Result<Change, Box<dyn Error>> {
        let mut change = change(Some(S::Running), S::Running)?;
        change.refused = Some(refusal(wanted, RefusalKind::WaitsOn, Vec::new()));
        Ok(change)
    };
    let mut asks = change(Some(S::Pending), S::Blocked)?;
    asks.asks = true;
    let cases = [
        (refused(S::Done)?, "Not finished"),
        (refused(S::Running)?, "Can't start"),
        (refused(S::Abandoned)?, "Not changed"),
        (asks, "Needs you"),
        (change(Some(S::Pending), S::Blocked)?, "Waiting"),
        (change(Some(S::Running), S::Failed)?, "Failed"),
        (change(Some(S::Pending), S::Abandoned)?, "Dropped"),
        (change(Some(S::Pending), S::Running)?, "Started"),
        (change(Some(S::Running), S::Done)?, "Finished"),
        (change(None, S::Pending)?, "Added"),
        (change(Some(S::Failed), S::Pending)?, "Back to do"),
        (change(Some(S::Pending), S::Pending)?, "No change"),
    ];
    for (change, verb) in cases {
        assert_eq!(change.verb(), verb, "{change:?}");
    }
    Ok(())
}

#[test]
fn a_refusal_reads_as_a_sentence_without_the_plans_vocabulary() -> TestResult {
    let failed = refusal(
        S::Done,
        RefusalKind::CheckFailed,
        vec![
            check("prüfung-ü", Some("exit 1: no such file."))?,
            check("always", None)?,
            check("lint", Some("  "))?,
            check("fmt", None)?,
        ],
    );
    assert_eq!(
        failed.sentence(),
        "Check “prüfung-ü” failed: exit 1: no such file. Check “lint” failed. \
         “always” and “fmt” passed."
    );
    let bare = refusal(S::Done, RefusalKind::CheckFailed, Vec::new());
    assert_eq!(bare.sentence(), "the engine's own sentence");
    let mut waits = refusal(S::Running, RefusalKind::WaitsOn, Vec::new());
    assert_eq!(waits.sentence(), "An earlier step has to finish first.");
    waits.after = Some(2);
    assert_eq!(waits.sentence(), "Step 2 has to finish first.");
    let changed = refusal(S::Done, RefusalKind::ChecksChanged, Vec::new());
    assert_eq!(
        changed.sentence(),
        "Its checks were edited after it started. Start the step again to use the new checks."
    );
    let other = refusal(
        S::Done,
        RefusalKind::Other("illegal_step".to_owned()),
        Vec::new(),
    );
    assert_eq!(other.sentence(), "the engine's own sentence");
    Ok(())
}

fn fixture(name: &str) -> Result<String, Box<dyn Error>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/plan_row")
        .join(name);
    Ok(std::fs::read_to_string(path)?)
}

/// The fixtures are the runtime's own `details.plan`, printed by `plan_rows` in yi-runtime's
/// integration suite from a real `PlanTool` run.
#[test]
fn a_recorded_plan_call_reads_back_to_the_same_bytes() -> TestResult {
    for name in ["opened-v1.json", "done-refused-v1.json"] {
        let bytes = fixture(name)?;
        let call: PlanCall = serde_json::from_str(&bytes)?;
        assert_eq!(serde_json::to_string(&call)? + "\n", bytes, "{name}");
        let read = PlanCall::read(&json!({"plan": serde_json::from_str::<Value>(&bytes)?}));
        assert_eq!(read.as_ref(), Some(&call), "{name}");
    }
    let refused: PlanCall = serde_json::from_str(&fixture("done-refused-v1.json")?)?;
    let checks = (refused.changes.first())
        .and_then(|change| change.refused.as_ref())
        .map(|refusal| refusal.kind.clone());
    assert_eq!(checks, Some(RefusalKind::CheckFailed));
    Ok(())
}

#[test]
fn keys_a_later_runtime_adds_survive_a_round_trip() -> TestResult {
    let mut value: Value = serde_json::from_str(&fixture("done-refused-v1.json")?)?;
    value["later"] = json!({"kept": true});
    value["changes"][0]["later"] = json!("ünknown");
    value["changes"][0]["refused"]["kind"] = json!("rate_limited");
    value["changes"][0]["refused"]["later"] = json!(1);
    value["changes"][0]["refused"]["checks"][0]["later"] = json!(null);
    value["steps"] = json!([{"label": "build", "state": "pending", "later": [2]}]);
    let call: PlanCall = serde_json::from_value(value.clone())?;
    assert_eq!(serde_json::to_value(&call)?, value);
    Ok(())
}

/// The records are the runtime's own, from the session recorded with the real binary: the set
/// that starts `test` lists it first, and the drop of `announce` leaves four rows.
#[test]
fn a_step_keeps_the_number_it_was_listed_with() -> TestResult {
    let mut places = yi_types::plan_row::Places::default();
    let mut opened: PlanCall = serde_json::from_str(&fixture("opened-v1.json")?)?;
    places.settle(&mut opened);
    let numbered: Vec<u32> = opened.steps.iter().map(|step| step.at).collect();
    assert_eq!(numbered, (1..=5).collect::<Vec<u32>>());
    let second = opened.steps.get(1).map(|step| step.label.clone());
    let last = opened.steps.last().map(|step| step.label.clone());
    let (second, last) = second.zip(last).ok_or("five steps")?;
    let moved = |label: &TodoLabel, to: &str| {
        json!({"plan": opened.plan, "done": 1, "total": 5, "changes": [
            {"label": label, "at": 1, "of": 5, "from": "pending", "to": to}]})
    };
    let mut started: PlanCall = serde_json::from_value(moved(&second, "running"))?;
    places.settle(&mut started);
    let read = |call: &PlanCall| call.changes.first().map(|change| (change.at, change.of));
    assert_eq!(read(&started), Some((2, 5)));
    let mut dropped: PlanCall = serde_json::from_value(moved(&last, "abandoned"))?;
    places.settle(&mut dropped);
    assert_eq!(read(&dropped), Some((5, 5)));
    Ok(())
}

/// Dies with the first step of a second plan read as "6 of 8": the numbers the first plan's
/// rows were listed with carried into the next one.
#[test]
fn a_second_plan_numbers_its_steps_from_one() -> TestResult {
    let mut places = yi_types::plan_row::Places::default();
    let mut first: PlanCall = serde_json::from_str(&fixture("opened-v1.json")?)?;
    places.settle(&mut first);
    let mut next: Value = serde_json::from_str(&fixture("opened-v1.json")?)?;
    next["plan"] = json!("write-the-notes");
    next["steps"][0]["label"] = json!("outline");
    next["changes"][0]["label"] = json!("outline");
    let mut next: PlanCall = serde_json::from_value(next)?;
    places.settle(&mut next);
    let read = |call: &PlanCall| call.changes.first().map(|change| (change.at, change.of));
    assert_eq!(read(&next), Some((1, 5)));
    Ok(())
}

#[test]
fn a_call_read_before_any_list_keeps_the_engines_numbers() -> TestResult {
    let mut call: PlanCall = serde_json::from_str(&fixture("done-refused-v1.json")?)?;
    let before = call.clone();
    yi_types::plan_row::Places::default().settle(&mut call);
    assert_eq!(call, before);
    Ok(())
}

/// The detail is the engine's own for a command check that printed nothing, as the session
/// recorded with the real binary holds it: it read "exit 1:." on screen.
#[test]
fn a_check_that_printed_nothing_ends_its_sentence_cleanly() -> TestResult {
    let checks = vec![check("built", Some("exit 1: "))?, check("always", None)?];
    let failed = refusal(S::Done, RefusalKind::CheckFailed, checks);
    assert_eq!(
        failed.sentence(),
        "Check “built” failed: exit 1. “always” passed."
    );
    Ok(())
}
