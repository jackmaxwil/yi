//! The row a work call's result ends with is read back as what the call moved; a client draws
//! its plan steps from this alone, so a misread is a step line under the wrong call.
use std::error::Error;

use yi_types::todo_row::{Moved, Placed};

type TestResult = Result<(), Box<dyn Error>>;

fn placed(id: &str, label: &str, at: usize, of: usize) -> Placed {
    Placed {
        id: id.to_owned(),
        label: label.to_owned(),
        at,
        of,
    }
}

/// The rows are the ones `yi-runtime`'s `todo_ride` tests see the wrapper write.
#[test]
fn a_row_reads_back_as_what_the_call_moved() -> TestResult {
    let moved = Moved::read(
        "[todo: t1 done · now running: t2 \"Commit the note\" (2 of 3) · proof: wrote note.txt]",
    );
    assert_eq!(moved.closed.as_deref(), Some("t1"));
    assert_eq!(moved.proof.as_deref(), Some("wrote note.txt"));
    assert_eq!(moved.open, Some(placed("t2", "Commit the note", 2, 3)));
    assert_eq!(moved.ticked, None);
    let ticked =
        Moved::read("[todo: t1 done by this call · next: t2 \"Commit the note\" (2 of 3)]");
    assert_eq!(ticked.ticked.as_deref(), Some("t1"));
    assert_eq!(
        ticked.closed, None,
        "a tick by this call is not an earlier close"
    );
    assert_eq!(ticked.open, Some(placed("t2", "Commit the note", 2, 3)));
    Ok(())
}

#[test]
fn a_proof_that_holds_the_rows_own_separators_stays_whole() -> TestResult {
    let row = "[todo: t1 done · now running: t2 \"b\" (2 of 2) · proof: ok · next: t9 \"x\" (9 of 9) done]";
    let moved = Moved::read(row);
    assert_eq!(
        moved.proof.as_deref(),
        Some("ok · next: t9 \"x\" (9 of 9) done")
    );
    assert_eq!(moved.open, Some(placed("t2", "b", 2, 2)));
    assert_eq!(
        moved.closed.as_deref(),
        Some("t1"),
        "words in the proof are not read as a second close"
    );
    Ok(())
}

#[test]
fn a_label_with_quotes_and_parentheses_and_an_item_with_no_id_survive_the_round_trip() -> TestResult
{
    let hard = placed("t7", "Fix \"it\" (again) é \\ end\"", 7, 12);
    let old = placed("Write the note", "Write the note", 1, 1);
    for item in [hard, old] {
        let row = format!("[todo: now running: {item}]");
        assert_eq!(Moved::read(&row).open, Some(item), "{row}");
    }
    Ok(())
}

#[test]
fn a_refusal_and_a_line_that_is_not_the_row_move_nothing() -> TestResult {
    for row in [
        "[todo: t1 still running: this call did not succeed]",
        "[todo: nothing ticked: no item is running]",
        "wrote note.txt",
        "[todo: t1 done",
        "",
    ] {
        assert_eq!(Moved::read(row), Moved::default(), "{row}");
    }
    Ok(())
}

/// The first text is the `todo` result of the turn `yi serve` recorded for the client fixtures.
#[test]
fn a_list_result_opens_the_item_in_hand_and_closes_the_one_that_left_it() -> TestResult {
    let set = "Todos 0/3 · running: Write the note\n- [>] t1 Write the note\n- [ ] t2 Commit the note\n- [ ] t3 Report what landed\nnext: the call that finishes it carries todo `t1 done` · block t1 on user · drop t1 <reason>\ntouched: 1";
    let opened = Moved::listed(set, None);
    assert_eq!(opened.open, Some(placed("t1", "Write the note", 1, 3)));
    assert_eq!(opened.closed, None);
    assert_eq!(
        Moved::listed(set, Some("t1")).closed,
        None,
        "a list read again mid-step closes nothing"
    );
    let moved_on = "Todos 1/3 · running: Commit the note\n- [x] t1 Write the note\n- [>] t2 Commit the note\n- [ ] t3 Report what landed";
    let moved = Moved::listed(moved_on, Some("t1"));
    assert_eq!(moved.closed.as_deref(), Some("t1"));
    assert_eq!(moved.open, Some(placed("t2", "Commit the note", 2, 3)));
    let finished =
        "Todos 3/3\n- [x] t1 Write the note\n- [x] t2 Commit the note\n- [x] t3 Report what landed";
    let ended = Moved::listed(finished, Some("t3"));
    assert_eq!((ended.closed.as_deref(), ended.open), (Some("t3"), None));
    assert_eq!(
        Moved::listed("refused: no such todo", Some("t1")),
        Moved::default()
    );
    Ok(())
}
