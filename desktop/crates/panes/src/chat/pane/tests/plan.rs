//! A plan drawn in process from a real server's recording: a `plan` call as a row a change, a
//! run of one refusal folded, and the spec and the TODO list as tables that change in place.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{ElementInfo, Runtime};
use yd_core::wire::replay::{play, play_line};
use yd_ui::win::{Hub, Win};

use super::super::View;
use super::super::scenes::{
    LIFE, life_before, plan_dropped, plan_finished, plan_groups, plan_made, plan_needs_you,
    plan_refused, plan_swamped, spec_met, spec_missing, spec_new,
};
use super::{draw, press, texts};

type Check = Result<(), Box<dyn Error>>;

const READING: (f32, f32) = (780.0, 900.0);
const WIDE: (f32, f32) = (1200.0, 900.0);

/// The words inside `key` line by line, left to right: a chip's words sit a point lower than
/// the row's, so lines are read by their middles.
pub(super) fn inside(tree: &[ElementInfo], key: &str) -> Result<String, Box<dyn Error>> {
    let outer = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    let [x, y, w, h] = outer
        .ok_or_else(|| format!("no {key} in {}", texts(tree)))?
        .rect;
    let within = |r: [f32; 4]| {
        r[0] >= x - 0.5 && r[1] >= y - 0.5 && r[0] < x + w && r[1] + r[3] <= y + h + 0.5
    };
    let mut live: Vec<&ElementInfo> = (tree.iter())
        .filter(|e| !e.exiting && e.text.is_some() && within(e.rect))
        .collect();
    let line = |e: &ElementInfo| ((e.rect[1] + e.rect[3] / 2.0) / 8.0).round();
    live.sort_by(|a, b| {
        (line(a), a.rect[0])
            .partial_cmp(&(line(b), b.rect[0]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let words: Vec<&str> = live.iter().filter_map(|e| e.text.as_deref()).collect();
    Ok(words.join(" "))
}

fn shows(tree: &[ElementInfo], key: &str) -> bool {
    tree.iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
}

/// What the app sends to Yi from here on, a line a request.
pub(super) fn sent(rt: &mut Runtime<Win>) -> Result<Rc<RefCell<Vec<String>>>, Box<dyn Error>> {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&sent);
    rt.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let yd_core::msg::Effect::Wire(request) = effect {
            log.borrow_mut().push(request.line);
        }
    });
    Ok(sent)
}

fn reply(sent: &RefCell<Vec<String>>) -> Result<String, Box<dyn Error>> {
    let lines = sent.borrow();
    let reply = lines.iter().find(|line| line.contains("session/prompt"));
    Ok(reply
        .ok_or_else(|| format!("no reply sent: {lines:?}"))?
        .clone())
}

#[test]
fn a_made_plan_is_the_todo_table_with_a_ring_a_step() -> Check {
    let rt = draw(plan_made, READING)?;
    let tree = rt.elements();
    assert_eq!(inside(&tree, "chat-0.todo.title")?, "TODO 0/5");
    assert_eq!(
        inside(&tree, "chat-0.todo.row.5")?,
        "5 Land: full desktop gate, every budget, scene pictures, change file"
    );
    assert!(
        !shows(&tree, "chat-0.step.call-1.made"),
        "the call that made it draws no second list"
    );
    Ok(())
}

/// The line of a folded run, which a press opens.
fn folded(tree: &[ElementInfo]) -> Option<&str> {
    let mut keys = tree.iter().filter_map(|e| e.key.as_deref());
    keys.find(|k| k.contains(".work.") && !k.ends_with(".run"))
}

#[test]
fn a_run_of_only_todo_calls_has_no_line_that_opens_to_nothing() -> Check {
    fn asked(hub: &mut Hub) {
        plan_needs_you(hub);
        View::Collapsed.first(hub);
    }
    let tree = draw(asked, READING)?.elements();
    assert_eq!(folded(&tree), None);
    assert!(shows(&tree, "chat-0.todo"));
    Ok(())
}

#[test]
fn a_fold_keeps_both_tables_and_a_step_its_place_in_the_whole_list() -> Check {
    fn collapsed(hub: &mut Hub) {
        spec_missing(hub);
        View::Collapsed.first(hub);
    }
    let tree = draw(collapsed, READING)?.elements();
    assert!(folded(&tree).is_some(), "the run is one line");
    assert!(shows(&tree, "chat-0.todo") && shows(&tree, "chat-0.spec"));
    let tree = draw(spec_missing, READING)?.elements();
    let said = texts(&tree);
    assert!(
        said.contains("7 of 10 · Hand back the four items"),
        "{said}"
    );
    Ok(())
}

/// The recorded turn with its `todo set` sent again after the second step's first call.
fn relisted(hub: &mut Hub) {
    const PLAN: &str = include_str!("../../../../../../fixtures/wire/plan-steps.jsonl");
    let ended = r#""type":"tool_execution_end","toolCallId":"p3""#;
    let again = PLAN.lines().filter(|line| {
        line.contains(r#""toolCallId":"p1""#) && line.contains(r#""type":"tool_execution_"#)
    });
    let again: Vec<String> = again
        .map(|line| {
            line.replace(r#""toolCallId":"p1""#, r#""toolCallId":"p9""#)
                .replace(
                    r"- [>] t1 Write the note\n- [ ] t2",
                    r"- [x] t1 Write the note\n- [>] t2",
                )
        })
        .collect();
    // The stream refuses a gap, so the sent-again events take the next numbers.
    let (mut shift, mut last) = (0_u64, 0_u64);
    for line in PLAN.lines() {
        let held = line.contains(ended).then_some(&again);
        let sent = std::iter::once(line).chain(held.into_iter().flatten().map(String::as_str));
        for (nth, line) in sent.enumerate() {
            // The turn draws the calls its messages name.
            let line = match line.contains(r#""type":"message_end""#) {
                true if line.contains(r#""toolCall","id":"p3""#) => line.replacen(
                    r#"}}],"api""#,
                    r#"}},{"type":"toolCall","id":"p9","name":"todo","arguments":{}}],"api""#,
                    1,
                ),
                _ => line.to_owned(),
            };
            let event = line.rsplit_once(r#""seq":"#);
            let line = match event.filter(|_| line.contains(r#""_yi/event""#)) {
                Some((head, tail)) => {
                    let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
                    let number: String = tail.chars().take_while(char::is_ascii_digit).collect();
                    let number: u64 = number.parse().unwrap_or(0);
                    if nth > 0 {
                        (shift, last) = (shift + 1, last + 1);
                    } else {
                        last = number + shift;
                    }
                    format!(r#"{head}"seq":{last}{rest}"#)
                }
                None => line,
            };
            let _ = play_line(&mut hub.model, &line);
        }
    }
}

#[test]
fn a_list_set_during_a_step_stays_when_the_step_folds() -> Check {
    let tree = draw(relisted, READING)?.elements();
    assert!(shows(&tree, "chat-0.todo"), "{}", texts(&tree));
    Ok(())
}

#[test]
fn a_question_is_asked_once_in_its_row_and_its_options_send_the_reply() -> Check {
    let mut rt = draw(plan_needs_you, READING)?;
    let tree = rt.elements();
    assert_eq!(
        inside(&tree, "chat-0.todo.row.1.title")?,
        "Go ahead and build with these limits: 500 lines, 2,000 characters, 64 KiB?"
    );
    assert!(
        !shows(&tree, "chat-0.step.call-2.change.1"),
        "the call that asked does not ask again under the table"
    );
    let sent = sent(&mut rt)?;
    press(&mut rt, "chat-0.todo.row.1.option.2")?;
    let reply = reply(&sent)?;
    assert!(
        reply.contains(r#""text":"Change the limits first""#),
        "the option's own words go as the reply: {reply}"
    );
    Ok(())
}

#[test]
fn words_typed_in_a_questions_field_are_sent_and_the_field_is_emptied() -> Check {
    let mut rt = draw(plan_needs_you, READING)?;
    let pane = yd_core::ids::PaneId(0);
    let field = yd_ui::win::field(pane, crate::chat::plan::ANSWER);
    let typed = rune::TextEdit::new("Only the first two");
    rt.state.edits.insert(field, typed);
    let sent = sent(&mut rt)?;
    press(&mut rt, "chat-0.todo.row.1.answer.send")?;
    let reply = reply(&sent)?;
    assert!(reply.contains(r#""text":"Only the first two""#), "{reply}");
    assert!(
        rt.state
            .edits
            .get(&field)
            .is_some_and(|edit| edit.text.is_empty())
    );
    Ok(())
}

/// Dies with an answered question's buttons still live: a press sent a reply to a question
/// the step no longer asked.
#[test]
fn an_answered_question_keeps_its_options_as_words() -> Check {
    let rt = draw(plan_finished, READING)?;
    let tree = rt.elements();
    assert!(!shows(&tree, "chat-0.step.call-2.change.1.option.1"));
    let words = inside(&tree, "chat-0.step.call-2.change.1.options")?;
    assert!(words.starts_with("1 Build it with these limits"), "{words}");
    Ok(())
}

#[test]
fn three_refused_finishes_are_one_block_and_the_next_step_ends_it() -> Check {
    let rt = draw(plan_finished, READING)?;
    let tree = rt.elements();
    for folded in ["chat-0.step.call-4", "chat-0.step.call-5"] {
        assert!(!shows(&tree, folded), "{folded} is folded into the run");
    }
    let block = inside(&tree, "chat-0.step.call-6")?;
    assert_eq!(
        block,
        "Not finished 1 of 5 Add budget rows that measure the three lags, red today 3 tries \
         Its checks were edited after it started. Start the step again to use the new checks. \
         First try: check “red-before-fix” failed: exit 1. “rows” passed."
    );
    let failed = inside(&tree, "chat-0.step.call-7")?;
    assert_eq!(
        failed,
        "Failed 1 of 5 Add budget rows that measure the three lags, red today \
         its checks were edited after it started",
        "a failure is its own row, with its cause"
    );
    Ok(())
}

#[test]
fn a_started_step_says_the_answer_chosen_and_a_finished_one_its_checks() -> Check {
    let rt = draw(plan_finished, READING)?;
    let tree = rt.elements();
    let started = inside(&tree, "chat-0.step.call-3")?;
    assert_eq!(
        started,
        "Started 1 of 5 Add budget rows that measure the three lags, red today \
         You chose: Build it with these limits"
    );
    let finished = inside(&tree, "chat-0.step.call-9")?;
    assert_eq!(
        finished,
        "Finished 1 of 5 Add budget rows that measure the three lags, red today 2 checks passed"
    );
    Ok(())
}

#[test]
fn a_step_keeps_the_number_it_was_listed_with_while_the_engine_reorders_rows() -> Check {
    // The engine lists a row a call names first: it numbered both of these 1 of 5.
    let rt = draw(plan_dropped, READING)?;
    let tree = rt.elements();
    let started = inside(&tree, "chat-0.step.call-10")?;
    assert!(
        started.starts_with("Started 2 of 5 Keep each"),
        "{started:?}"
    );
    let dropped = inside(&tree, "chat-0.step.call-11")?;
    assert_eq!(
        dropped,
        "Dropped 5 of 5 Land: full desktop gate, every budget, scene pictures, change file \
         No commit or push was asked for, so there is nothing to land."
    );
    Ok(())
}

/// The plan's opening call as a server before the record would send it: no `plan` under its
/// details.
fn unrecorded(hub: &mut Hub) {
    let before = life_before("\"call-2\"", 1);
    let bare = before.replace(r#""rawOutput":{"plan":"#, r#""rawOutput":{"was":"#);
    let bare = bare.replace(r#""details":{"plan":"#, r#""details":{"was":"#);
    let _ = play(&mut hub.model, &bare);
}

#[test]
fn a_plan_call_with_no_record_keeps_the_generic_row() -> Check {
    let rt = draw(unrecorded, READING)?;
    let tree = rt.elements();
    let verb = inside(&tree, "chat-0.step.call-1.verb")?;
    assert_eq!(verb, "plan", "the generic row names the tool");
    assert!(
        !shows(&tree, "chat-0.step.call-1.made"),
        "and draws no plan rows"
    );
    assert!(
        LIFE.contains(r#""rawOutput":{"plan":"#),
        "the recording carries the record"
    );
    Ok(())
}

#[test]
fn a_refused_step_says_why_until_it_moves() -> Check {
    let refused = draw(plan_refused, READING)?;
    assert_eq!(
        inside(&refused.elements(), "chat-0.todo.row.1")?,
        "Add budget rows that measure the three lags, red today 1 Its checks were edited after \
         it started. Start the step again to use the new checks."
    );
    let finished = draw(plan_finished, READING)?;
    let tree = finished.elements();
    assert!(shows(&tree, "chat-0.todo.row.1"));
    assert!(
        !shows(&tree, "chat-0.todo.row.1.why"),
        "the step moved on, so the refusal went with it"
    );
    Ok(())
}

#[test]
fn a_dropped_step_is_not_drawn_and_is_not_counted() -> Check {
    let rt = draw(plan_dropped, READING)?;
    let tree = rt.elements();
    assert!(inside(&tree, "chat-0.todo.title")?.starts_with("TODO 1/4"));
    let table = inside(&tree, "chat-0.todo.frame")?;
    assert!(!table.contains("Land: full desktop gate"), "{table:?}");
    Ok(())
}

#[test]
fn nine_dropped_steps_among_eleven_live_ones_leave_the_live_ones_alone() -> Check {
    let rt = draw(plan_swamped, WIDE)?;
    let tree = rt.elements();
    let line = inside(&tree, "chat-0.rest.todo.line")?;
    assert!(line.starts_with("TODO 6/11"), "{line:?}");
    assert_eq!(inside(&tree, "chat-0.environment.todo")?, "TODO 6/11");
    assert!(!texts(&tree).contains("Archive the plan"));
    Ok(())
}

#[test]
fn finished_groups_are_a_row_each_and_a_press_lists_their_steps() -> Check {
    let mut rt = draw(plan_groups, WIDE)?;
    let tree = rt.elements();
    assert_eq!(
        inside(&tree, "chat-0.todo.title")?,
        "TODO 1/5",
        "the list mirrors the plan, so its own six rows are not counted"
    );
    assert_eq!(
        inside(&tree, "chat-0.todo.group.0")?.trim(),
        "Investigate 4"
    );
    assert_eq!(
        inside(&tree, "chat-0.todo.group.2")?.trim(),
        "Stop notebook and reader lag 1/5"
    );
    assert_eq!(
        inside(&tree, "chat-0.todo.row.8")?,
        "8 Keep each notebook cell's input between redraws and cap it at 500 lines",
        "the plan's second step, after the six of the list's own"
    );
    assert!(!shows(&tree, "chat-0.todo.row.1"));
    press(&mut rt, "chat-0.todo.group.0")?;
    assert!(shows(&rt.elements(), "chat-0.todo.row.1"));
    Ok(())
}

/// A list of two groups whose first holds only dropped steps.
fn gone_group(hub: &mut Hub) {
    let _ = play(&mut hub.model, LIFE);
    let item = |id: u8, state: &str| {
        format!(
            r#"{{"id":"t{id}","label":"Step {id}","state":"{state}","attempt":1,"refusals":0}}"#
        )
    };
    let phase = |name: &str, items: &[String]| {
        format!(r#"{{"name":"{name}","items":[{}]}}"#, items.join(","))
    };
    let list = format!(
        r#"{{"format":2,"phases":[{},{}],"nextId":5}}"#,
        phase("Old", &[item(1, "abandoned"), item(2, "abandoned")]),
        phase("New", &[item(3, "running"), item(4, "pending")]),
    );
    let frame = format!(
        r#"{{"dir":"recv","frame":{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"01a23e36-afdd-7770-a3ac-17ddbc945255","update":{{"sessionUpdate":"_yi/todo","list":{list}}}}}}}}}"#
    );
    let _ = play(&mut hub.model, &frame);
}

#[test]
fn a_group_of_only_dropped_steps_is_not_drawn() -> Check {
    let rt = draw(gone_group, READING)?;
    let tree = rt.elements();
    assert_eq!(inside(&tree, "chat-0.todo.title")?, "TODO 0/2");
    assert!(!inside(&tree, "chat-0.todo.frame")?.contains("Old"));
    Ok(())
}

/// Dies with a list that takes a third of a phone's screen: it is one line that says a question
/// waits, and opened, every word of it stays inside the screen.
#[test]
fn a_phones_list_is_one_line_until_it_is_opened() -> Check {
    let phone = |hub: &mut Hub| {
        plan_needs_you(hub);
        hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
    };
    let mut rt = draw(phone, (320.0, 700.0))?;
    let line = "chat-0.rest.todo.line";
    assert_eq!(
        inside(&rt.elements(), line)?,
        "TODO 0/5 Go ahead and build with these limits: 500 lines, 2,000 characters, 64 KiB?"
    );
    assert!(!shows(&rt.elements(), "chat-0.rest.todo.sheet"));
    press(&mut rt, line)?;
    let tree = rt.elements();
    assert!(shows(&tree, "chat-0.rest.todo.row.1.option.1"));
    let under = |e: &&ElementInfo| {
        let key = e.key.as_deref();
        key.is_some_and(|key| key.starts_with("chat-0.rest.todo"))
    };
    for e in tree.iter().filter(under) {
        let [x, _, w, _] = e.rect;
        assert!(x + w <= 320.5, "{:?} runs to {}", e.key, x + w);
    }
    press(&mut rt, line)?;
    assert!(!shows(&rt.elements(), "chat-0.rest.todo.sheet"));
    Ok(())
}

#[test]
fn a_spec_turned_down_says_why_and_the_one_made_after_it_is_a_table() -> Check {
    let rt = draw(spec_new, WIDE)?;
    let tree = rt.elements();
    assert_eq!(inside(&tree, "chat-0.spec.title")?, "Spec 0/4");
    assert_eq!(
        inside(&tree, "chat-0.spec.row.R3")?,
        "R3 What was still to do outstanding work itemised, including what was never started"
    );
    let refused = inside(&tree, "chat-0.spec.s1")?;
    assert_eq!(refused, "Spec ../report.md is outside the project folder");
    Ok(())
}

/// Dies with a second table a check: the reader was shown four requests again to learn of one.
#[test]
fn a_later_check_changes_the_table_where_it_stands() -> Check {
    let rt = draw(spec_missing, WIDE)?;
    let tree = rt.elements();
    assert_eq!(inside(&tree, "chat-0.spec.title")?, "Spec 3/4");
    assert_eq!(inside(&tree, "chat-0.spec.s3")?, "Spec 3/4", "one line");
    assert_eq!(
        inside(&tree, "chat-0.rest.spec.line")?,
        "Spec 3/4 What was finished before that",
        "the line over the composer names the request that is missing"
    );
    assert_eq!(inside(&tree, "chat-0.environment.spec")?, "Spec 3/4");
    Ok(())
}

#[test]
fn a_spec_whose_requests_are_all_met_is_one_line_that_opens() -> Check {
    let mut rt = draw(spec_met, WIDE)?;
    let tree = rt.elements();
    assert_eq!(inside(&tree, "chat-0.spec")?, "Spec 4/4");
    assert!(!shows(&tree, "chat-0.rest.spec.line"));
    press(&mut rt, "chat-0.spec.title")?;
    assert!(shows(&rt.elements(), "chat-0.spec.row.R1"));
    Ok(())
}

#[test]
fn a_phones_missing_request_opens_to_what_its_check_wants() -> Check {
    let phone = |hub: &mut Hub| {
        spec_missing(hub);
        hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
    };
    let mut rt = draw(phone, (390.0, 2400.0))?;
    let row = "chat-0.spec.row.R2";
    assert_eq!(
        inside(&rt.elements(), row)?,
        "What was finished before that R2"
    );
    press(&mut rt, row)?;
    let opened = inside(&rt.elements(), row)?;
    assert!(opened.contains("the shared-feeds head"), "{opened:?}");
    Ok(())
}
