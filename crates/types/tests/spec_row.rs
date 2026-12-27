//! The record a `spec` result carries: a screen counts, marks and picks its first row from it.
use std::error::Error;

use serde_json::Value;
use yi_types::spec_row::{KEY, Mark, SpecCall};

type TestResult = Result<(), Box<dyn Error>>;

/// `details` of a check with one of four requests missing, from a real `yi serve`.
const CHECKED: &str = include_str!("fixtures/spec_row/checked-v1.json");

#[test]
fn a_recorded_check_reads_back_to_the_same_bytes() -> TestResult {
    let details: Value = serde_json::from_str(CHECKED)?;
    let call = SpecCall::read(&details).ok_or("no record")?;
    let kept = details.get(KEY).ok_or("no key")?;
    assert_eq!(serde_json::to_string(&call)?, serde_json::to_string(kept)?);
    Ok(())
}

#[test]
fn a_change_after_the_check_unsettles_what_passed_and_leaves_the_missing_one_first() -> TestResult {
    let mut call = SpecCall::read(&serde_json::from_str(CHECKED)?).ok_or("no record")?;
    let marks = |call: &SpecCall| -> Vec<Mark> { call.rows.iter().map(|r| call.mark(r)).collect() };
    assert_eq!(call.count(), (3, 4));
    assert_eq!(
        marks(&call),
        [Mark::Passed, Mark::Failed, Mark::Passed, Mark::Passed]
    );
    call.stale = true;
    assert_eq!(
        marks(&call),
        [Mark::Stale, Mark::Failed, Mark::Stale, Mark::Stale]
    );
    let first = call.first().map(|row| row.text.as_str());
    assert_eq!(first, Some("What was finished before that"));
    Ok(())
}

#[test]
fn a_spec_with_every_request_met_is_whole_only_while_no_file_changed() -> TestResult {
    let mut call = SpecCall::read(&serde_json::from_str(CHECKED)?).ok_or("no record")?;
    call.rows.retain(|row| row.mark(false) == Mark::Passed);
    assert!(call.whole());
    call.stale = true;
    assert!(!call.whole(), "a stale pass is not a pass");
    assert!(!SpecCall::default().whole(), "nothing asked is nothing met");
    Ok(())
}
