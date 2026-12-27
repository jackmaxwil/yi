//! A plan drawn in process from a real server's recording: a `plan` call as a row a change, a
//! run of one refusal folded, and the panel over the composer counting the open plan.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{ElementInfo, Runtime};
use yd_core::wire::replay::play;
use yd_ui::win::{Hub, Win};

use super::super::scenes::{
    LIFE, life_before, plan_dropped, plan_finished, plan_groups, plan_made, plan_needs_you,
    plan_refused, plan_swamped,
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

#[test]
fn a_made_plan_heads_its_steps_with_the_goal_and_each_says_what_it_follows() -> Check {
    let rt = draw(plan_made, READING)?;
    let tree = rt.elements();
    let made = inside(&tree, "chat-0.step.call-1.made")?;
    assert_eq!(made, "Plan made 5 steps Stop notebook and reader lag");
    let last = inside(&tree, "chat-0.step.call-1.listed.5")?;
    assert_eq!(
        last,
        "5 Land: full desktop gate, every budget, scene pictures, change file After 2, 3, 4"
    );
    let block = inside(&tree, "chat-0.step.call-1")?;
    assert!(
        !block.contains("Added"),
        "a made plan lists its rows once, not each as added: {block:?}"
    );
    Ok(())
}

#[test]
fn a_question_is_a_chip_and_its_options_send_the_reply() -> Check {
    let mut rt = draw(plan_needs_you, READING)?;
    let tree = rt.elements();
    let row = inside(&tree, "chat-0.step.call-2.change.1")?;
    assert_eq!(
        row,
        "Needs you 1 of 5 Add budget rows that measure the three lags, red today"
    );
    assert!(
        shows(&tree, "chat-0.step.call-2.change.1.chip"),
        "in a filled chip"
    );
    let question = inside(&tree, "chat-0.step.call-2.change.1.question")?;
    assert_eq!(
        question,
        "Go ahead and build with these limits: 500 lines, 2,000 characters, 64 KiB?"
    );
    let sent = sent(&mut rt)?;
    press(&mut rt, "chat-0.step.call-2.change.1.option.2")?;
    let lines = sent.borrow();
    let reply = lines.iter().find(|line| line.contains("session/prompt"));
    let reply = reply.ok_or_else(|| format!("no reply sent: {lines:?}"))?;
    assert!(
        reply.contains(r#""text":"Change the limits first""#),
        "the option's own words go as the reply: {reply}"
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
fn the_panel_shows_a_refusal_until_its_step_moves() -> Check {
    let refused = draw(plan_refused, READING)?;
    let panel = inside(&refused.elements(), "chat-0.plan-panel")?;
    assert_eq!(
        panel,
        "Plan 0 of 5 done Not finished Add budget rows that measure the three lags, red today \
         Its checks were edited after it started. Start the step again to use the new checks."
    );
    let finished = draw(plan_finished, READING)?;
    let panel = inside(&finished.elements(), "chat-0.plan-panel")?;
    assert_eq!(
        panel, "Plan 1 of 5 done",
        "the step moved on, so the refusal went with it"
    );
    Ok(())
}

#[test]
fn the_panel_asks_the_question_with_buttons_that_reply() -> Check {
    let mut rt = draw(plan_needs_you, READING)?;
    let tree = rt.elements();
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(
        panel.starts_with("Plan 0 of 5 done Needs you Add budget rows")
            && panel.contains("Go ahead and build with these limits"),
        "{panel:?}"
    );
    let sent = sent(&mut rt)?;
    press(&mut rt, "chat-0.plan-panel.option.1")?;
    let lines = sent.borrow();
    let reply = lines.iter().find(|line| line.contains("session/prompt"));
    let reply = reply.ok_or_else(|| format!("no reply sent: {lines:?}"))?;
    assert!(
        reply.contains(r#""text":"Build it with these limits""#),
        "{reply}"
    );
    Ok(())
}

#[test]
fn a_dropped_step_is_not_drawn_in_the_panel_and_is_not_counted() -> Check {
    let rt = draw(plan_dropped, READING)?;
    let tree = rt.elements();
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(
        panel.starts_with("Plan 1 of 4 done"),
        "the drop leaves four: {panel:?}"
    );
    assert!(!panel.contains("Land: full desktop gate"), "{panel:?}");
    assert!(!shows(&tree, "chat-0.plan-panel.dropped.0"));
    Ok(())
}

#[test]
fn nine_dropped_steps_among_eleven_live_ones_leave_the_live_ones_alone() -> Check {
    let rt = draw(plan_swamped, WIDE)?;
    let tree = rt.elements();
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(panel.starts_with("Plan 6 of 11 done"), "{panel:?}");
    for n in 0..9 {
        assert!(!shows(&tree, &format!("chat-0.plan-panel.dropped.{n}")));
    }
    assert!(
        !panel.contains("Dropped") && !panel.contains("Archive the plan"),
        "{panel:?}"
    );
    let side = inside(&tree, "chat-0.environment.plan")?;
    assert_eq!(side, "Plan 6 of 11 done");
    let listed = |at: u8| shows(&tree, &format!("chat-0.environment.todo.{at}"));
    assert!(
        listed(10) && !listed(11),
        "the side column lists the eleven live steps and no dropped one"
    );
    Ok(())
}

#[test]
fn three_groups_fold_the_finished_and_count_only_the_plans_rows() -> Check {
    let rt = draw(plan_groups, WIDE)?;
    let tree = rt.elements();
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(
        panel.starts_with("Plan 1 of 5 done"),
        "the list mirrors the plan, so its own six rows are not counted: {panel:?}"
    );
    let finished = inside(&tree, "chat-0.plan-panel.finished")?;
    assert_eq!(finished, "Investigate · Report 5 finished");
    let group = inside(&tree, "chat-0.plan-panel.group.0")?;
    assert_eq!(
        group,
        "Stop notebook and reader lag 1 of 5 Keep each notebook cell's input between redraws and cap it at 500 lines"
    );
    let side = inside(&tree, "chat-0.environment.plan")?;
    assert_eq!(
        side,
        "Plan 1 of 5 done",
        "the side column says the panel's count: {}",
        texts(&tree)
    );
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
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(
        panel.starts_with("Plan 0 of 2 done") && !panel.contains("Old"),
        "{panel:?}"
    );
    assert!(!shows(&tree, "chat-0.plan-panel.finished"));
    Ok(())
}

/// Dies with a plan that takes a third of a phone's screen: it is one line that says a question
/// waits, and opened, every word of it stays inside the screen.
#[test]
fn a_phones_plan_is_one_line_until_it_is_opened() -> Check {
    let phone = |hub: &mut Hub| {
        plan_needs_you(hub);
        hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
    };
    let mut rt = draw(phone, (320.0, 700.0))?;
    let tree = rt.elements();
    assert_eq!(
        inside(&tree, "chat-0.plan-fold")?,
        "▸ Plan 0/5 Needs you Add budget rows that measure the three lags, red today"
    );
    assert!(inside(&tree, "chat-0.plan-panel").is_err());
    press(&mut rt, "chat-0.plan-fold")?;
    let tree = rt.elements();
    let panel = inside(&tree, "chat-0.plan-panel")?;
    assert!(panel.contains("Build it with these limits"), "{panel:?}");
    let under = |e: &&ElementInfo| {
        let key = e.key.as_deref();
        key.is_some_and(|key| key.starts_with("chat-0.plan-panel"))
    };
    for e in tree.iter().filter(under) {
        let [x, _, w, _] = e.rect;
        assert!(x + w <= 320.5, "{:?} runs to {}", e.key, x + w);
    }
    press(&mut rt, "chat-0.plan-fold")?;
    assert!(inside(&rt.elements(), "chat-0.plan-panel").is_err());
    Ok(())
}
