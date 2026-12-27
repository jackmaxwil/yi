//! The collapsed view, drawn in process: a run of six cells as one line, what no fold hides,
//! and the run still going, a line for each of its newest batches.

use std::error::Error;

use rune::{ElementInfo, Runtime};
use yd_core::ids::WindowId;
use yd_core::reduce::turns::{CallId, ToolState};
use yd_ui::grid_view::view::narrow;
use yd_ui::win::{Hub, Win};

use super::super::scenes::agents::{CALL, Kid, family};
use super::super::scenes::waits;
use super::super::scenes::work::{
    MANY, done, failed, going, many, open, rows, trail, trail_answered, trail_thinking,
};
use super::super::{Chat, View};
use super::{draw, has, inside, pictured, press, texts};

type Check = Result<(), Box<dyn Error>>;

/// An iPhone's reading column.
const PHONE: (f32, f32) = (390.0, 750.0);
const LINE: &str = "chat-0.work.1.0";
const ORB: &str = "chat-0.orb";

fn finger(hub: &mut Hub, scene: fn(&mut Hub)) {
    scene(hub);
    hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
}

/// The keys drawn that hold `part`.
fn keyed(rt: &Runtime<Win>, part: &str) -> Vec<String> {
    let tree = rt.elements().into_iter().filter(|e| !e.exiting);
    let mut keys: Vec<String> = tree.filter_map(|e| e.key).collect();
    keys.retain(|key| key.contains(part));
    keys
}

/// The steps with a row, by call id.
fn steps(rt: &Runtime<Win>) -> Vec<String> {
    let row = |key: &String| {
        let id = key.strip_prefix("chat-0.step.")?;
        (!id.contains('.')).then(|| id.to_owned())
    };
    keyed(rt, ".step.").iter().filter_map(row).collect()
}

fn labelled(tree: &[ElementInfo], key: &str) -> Result<String, Box<dyn Error>> {
    let hit = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    let label = hit.and_then(|e| e.label.clone());
    label.ok_or_else(|| format!("no label on {key} in {}", texts(tree)).into())
}

/// Dies with the owner's screen of 2026-12-22: six cells and their thoughts took it whole, and
/// the answer under them was off its end.
#[test]
fn a_run_of_steps_is_one_line_over_the_answer_and_a_press_opens_it() -> Check {
    let mut rt = draw(|hub| finger(hub, done), PHONE)?;
    let line = inside(&rt.elements(), LINE)?;
    assert_eq!(line.trim(), "Worked 31 s · ran 6 cells");
    assert_eq!(steps(&rt), Vec::<String>::new(), "no step has a row");
    assert!(has(&rt.elements(), "Uploads are now limited to"));
    press(&mut rt, LINE)?;
    assert_eq!(steps(&rt), ["w0", "w1", "w2", "w3", "w4", "w5"]);
    let first = inside(&rt.elements(), "chat-0.step.w0")?;
    assert_eq!(first.trim(), "Read the upload route and its callers first.");
    press(&mut rt, LINE)?;
    assert_eq!(steps(&rt), Vec::<String>::new(), "a second press folds it");
    Ok(())
}

/// Dies with an `Open in IPython` under each of a turn's cells: it is in the step it opens.
#[test]
fn a_steps_code_and_its_ipython_link_are_in_the_opened_step_alone() -> Check {
    let mut rt = draw(|hub| finger(hub, open), PHONE)?;
    assert!(!has(&rt.elements(), "Open in IPython"));
    press(&mut rt, "chat-0.step.w1")?;
    let links = rt.elements().into_iter().filter(|e| !e.exiting);
    let links = links.filter(|e| e.text.as_deref() == Some("Open in IPython"));
    assert_eq!(links.count(), 1);
    assert!(has(&rt.elements(), "len(rows)"), "its code is drawn whole");
    Ok(())
}

/// Dies with a failed step no one can see from the folded line.
#[test]
fn a_folded_run_says_how_many_of_its_steps_failed() -> Check {
    let rt = draw(|hub| finger(hub, failed), PHONE)?;
    let line = inside(&rt.elements(), LINE)?;
    assert_eq!(line.trim(), "Worked 31 s · ran 6 cells · 1 failed");
    assert_eq!(
        labelled(&rt.elements(), LINE)?,
        "Open Worked 31 s · ran 6 cells · 1 failed"
    );
    Ok(())
}

/// What the lines of the trail say, top to bottom.
fn trail_of(rt: &Runtime<Win>) -> Vec<String> {
    let tree = rt.elements();
    let lines = tree.iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        let id = key.strip_prefix("chat-0.").unwrap_or_default();
        !e.exiting && (key == LINE || id.starts_with("trail.") && !id.ends_with(".rows"))
    });
    let said = lines.filter_map(|e| e.label.as_deref()?.split_once(' '));
    said.map(|(_, said)| said.to_owned()).collect()
}

/// The hub's threads after `scene`, put in the open window as the wire would.
fn becomes(rt: &mut Runtime<Win>, scene: fn(&mut Hub)) -> Check {
    let next = draw(scene, PHONE)?;
    let threads = next.state.hub.try_borrow()?.model.wire.threads.clone();
    rt.update(|win: &mut Win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            hub.model.wire.threads = threads;
        }
    });
    Ok(())
}

/// Dies with the owner's words of 2026-12-23: the reasoning went and nothing was in its place,
/// no line for a tool call or a batch of them.
#[test]
fn a_run_still_going_is_a_line_a_batch_and_the_older_ones_are_counted() -> Check {
    let rt = draw(|hub| finger(hub, trail), PHONE)?;
    assert_eq!(
        trail_of(&rt),
        [
            "3 earlier steps",
            "Searched “take_token”, read server.rs",
            "Changed limits.rs +24 −6",
            "Running cargo test -p atlas-api upload…",
        ]
    );
    assert_eq!(steps(&rt), Vec::<String>::new(), "a line, not a row a step");
    let orb = inside(&rt.elements(), ORB)?;
    assert!(orb.contains("Working…"), "the orb names no tool: {orb:?}");
    Ok(())
}

/// Dies with a line that opens nothing, or the count opening no more than one batch.
#[test]
fn a_press_on_a_batch_opens_its_steps_and_on_the_count_all_of_them() -> Check {
    let mut rt = draw(|hub| finger(hub, trail), PHONE)?;
    press(&mut rt, "chat-0.trail.2")?;
    assert_eq!(steps(&rt), ["g0", "r3"]);
    press(&mut rt, "chat-0.trail.2")?;
    assert_eq!(steps(&rt), Vec::<String>::new(), "a second press folds it");
    press(&mut rt, LINE)?;
    assert_eq!(steps(&rt).len(), 7, "{:?}", steps(&rt));
    Ok(())
}

/// Dies with the steps shut on their reader by the answer, or a line that takes two presses to
/// fold them again.
#[test]
fn a_batch_being_read_stays_open_once_the_run_is_over() -> Check {
    let mut rt = draw(|hub| finger(hub, trail), PHONE)?;
    press(&mut rt, "chat-0.trail.3")?;
    becomes(&mut rt, trail_answered)?;
    rt.frame(0.016);
    assert_eq!(steps(&rt).len(), 7, "open still");
    let line = labelled(&rt.elements(), LINE)?;
    assert!(
        line.contains("read 4 files, changed 1, ran 1 command, 1 more step"),
        "{line:?}"
    );
    press(&mut rt, LINE)?;
    assert_eq!(steps(&rt), Vec::<String>::new());
    let hub = rt.state.hub.try_borrow()?;
    let chat = hub.panes.get::<Chat>(Some(yd_ui::pane::SCENE_PANE));
    assert_eq!(chat.ok_or("no chat state")?.steps, Vec::<CallId>::new());
    Ok(())
}

/// Dies with the thought gone in one frame, its four lines' height with it.
#[test]
fn a_thought_glides_shut_into_the_line_of_what_it_led_to() -> Check {
    let block = |rt: &Runtime<Win>| -> Result<f32, Box<dyn Error>> {
        let key = format!("{LINE}.run");
        let tree = rt.elements();
        let run = tree.iter().find(|e| e.key.as_deref() == Some(&key));
        Ok(run.ok_or("no run")?.rect[3])
    };
    let settle = |rt: &mut Runtime<Win>| {
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
    };
    let mut rt = draw(|hub| finger(hub, trail_thinking), PHONE)?;
    settle(&mut rt);
    let thinking = block(&rt)?;
    assert!(has(&rt.elements(), "Now the tests."));
    becomes(&mut rt, trail)?;
    let mut heights = Vec::new();
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
        heights.push(block(&rt)?);
    }
    let rest = *heights.last().ok_or("no frame")?;
    assert!(rest < thinking - 40.0, "{thinking} to {rest}");
    let between = |h: &&f32| **h > rest + 2.0 && **h < thinking - 2.0;
    assert!(heights.iter().filter(between).count() >= 4, "{heights:?}");
    Ok(())
}

/// Dies with a turn at work that says nothing while the keyboard is up, which hides the orb.
#[test]
fn a_run_still_going_keeps_its_lines_while_the_keyboard_hides_the_orb() -> Check {
    let typing = |hub: &mut Hub| {
        finger(hub, going);
        narrow::set(hub, WindowId(0), true);
        let insets = Some(([59.0, 0.0, 34.0, 0.0], 300.0));
        narrow::edit(hub, WindowId(0), |one| one.insets = insets);
    };
    let rt = draw(typing, PHONE)?;
    assert_eq!(keyed(&rt, ORB), Vec::<String>::new());
    assert_eq!(trail_of(&rt).len(), 4, "{:?}", trail_of(&rt));
    Ok(())
}

/// Dies with a picture, a child agent or an approval nobody can answer hidden in a folded run.
#[test]
fn a_picture_a_child_and_a_lost_approval_are_drawn_beside_the_folded_run() -> Check {
    let folded = |hub: &mut Hub| {
        pictured(hub);
        View::Collapsed.first(hub);
    };
    let rt = draw(folded, (336.0, 750.0))?;
    assert!(steps(&rt).is_empty(), "folded: {:?}", steps(&rt));
    assert_eq!(keyed(&rt, ".step.t2.picture.").len(), 1, "the picture");
    let raised = |hub: &mut Hub| {
        let kids = [
            ("server", Kid::Working("src/server.rs")),
            ("tasks", Kid::Starting),
        ];
        family(hub, &kids, Some(CALL), 65_000);
        View::Collapsed.first(hub);
    };
    let rt = draw(raised, (780.0, 900.0))?;
    assert!(!keyed(&rt, ".spawned.sub-000").is_empty(), "the children");
    let lost = |hub: &mut Hub| {
        done(hub);
        let threads = hub.model.wire.threads.values_mut();
        let calls = threads.flat_map(|thread| thread.transcript.tools.values_mut());
        for call in calls.filter(|call| call.id.as_str() == "w3") {
            call.state = ToolState::Lost;
        }
    };
    let rt = draw(lost, PHONE)?;
    assert_eq!(steps(&rt), ["w3"], "the lost approval's step");
    assert!(has(&rt.elements(), "This approval was lost"));
    Ok(())
}

/// Dies with a long turn's line counting only its last 200 messages.
#[test]
fn a_run_longer_than_a_turn_draws_is_counted_from_its_first_step() -> Check {
    let mut rt = draw(|hub| finger(hub, many), PHONE)?;
    let line = inside(&rt.elements(), LINE)?;
    assert!(line.contains(&format!("ran {MANY} cells")), "{line:?}");
    press(&mut rt, LINE)?;
    let tree = rt.elements();
    let notice = format!("[…] 200 of {MANY} rows shown (newest)");
    assert!(has(&tree, &notice), "the cut is said where it is");
    Ok(())
}

/// Dies with a bar and a line under every wait of a turn that is long over: a real turn of 91
/// steps drew five on a screen.
#[test]
fn a_finished_wait_is_one_row_and_keeps_its_bar_for_the_opened_step() -> Check {
    let mut rt = draw(|hub| finger(hub, waits), PHONE)?;
    let limits = |rt: &Runtime<Win>, id: &str| keyed(rt, &format!(".step.{id}.measure")).len();
    assert_eq!(
        (limits(&rt, "c1"), limits(&rt, "c4")),
        (0, 1),
        "over, going"
    );
    press(&mut rt, "chat-0.step.c1")?;
    assert_eq!(limits(&rt, "c1"), 1);
    Ok(())
}

/// Dies with a phone's compact view back at two rows a step, or a Mac's at one.
#[test]
fn compact_is_a_row_a_step_under_a_finger_and_unchanged_under_a_mouse() -> Check {
    let rt = draw(|hub| finger(hub, rows), PHONE)?;
    assert_eq!(steps(&rt).len(), 6);
    assert_eq!(keyed(&rt, ".thought."), Vec::<String>::new());
    let read = inside(&rt.elements(), "chat-0.step.w1")?;
    assert_eq!(
        read.trim(),
        "Count how many requests one key sends in a minute. 6.2 s"
    );
    let rt = draw(rows, (780.0, 900.0))?;
    let thoughts = keyed(&rt, ".thought.");
    assert_eq!(thoughts.len(), 6, "a Mac keeps the thought's own line");
    let read = inside(&rt.elements(), "chat-0.step.w1")?;
    assert!(
        read.contains("rows = [") && read.contains("18204"),
        "{read:?}"
    );
    assert!(!read.contains("# the access log"), "a comment is no aim");
    Ok(())
}

/// Dies with a long run's rows paced as streamed text is: two hundred folded away over three
/// seconds with the pane empty under the line, and another view took two.
#[test]
fn a_long_run_folds_and_another_view_lands_in_under_a_second() -> Check {
    let after = |rt: &mut Runtime<Win>, frames: u8| -> Result<f32, Box<dyn Error>> {
        for _ in 0..frames {
            rt.frame(1.0 / 60.0);
        }
        let tree = rt.elements();
        let answer = |e: &&ElementInfo| {
            let words = e.text.as_deref().unwrap_or_default();
            !e.exiting && words.starts_with("Uploads are now limited to")
        };
        Ok(tree.iter().find(answer).ok_or("no answer")?.rect[1])
    };
    let mut rt = draw(|hub| finger(hub, many), PHONE)?;
    let rest = after(&mut rt, 240)?;
    rt.update(|win, _| View::Compact.choose(win));
    after(&mut rt, 240)?;
    rt.update(|win, _| View::Collapsed.choose(win));
    let drawn = after(&mut rt, 45)?;
    assert!((drawn - rest).abs() < 1.0, "{drawn}, {rest} at rest");
    let line = keyed(&rt, ".work.");
    let line = line.iter().find(|key| !key.ends_with(".run"));
    let line = line.ok_or("no line")?;
    press(&mut rt, line)?;
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    press(&mut rt, line)?;
    let folded = after(&mut rt, 45)?;
    assert!((folded - rest).abs() < 1.0, "{folded}, {rest} at rest");
    Ok(())
}
