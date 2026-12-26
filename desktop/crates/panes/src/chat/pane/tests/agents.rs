//! The table of the children a step started, drawn in process: its rows, its dots, a question
//! answered in its row, and the side column's counts.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{ElementInfo, Key, Runtime, Tx};
use yd_core::command::table::Target;
use yd_core::ids::{CommandId, Millis};
use yd_core::msg::{Msg, step};
use yd_ui::menu::command_box::install;
use yd_ui::win::{Hub, Win};

use super::super::child::OPEN;
use super::super::scenes::THREAD;
use super::super::scenes::agents::{CALL, Kid, Kids, family, one, outlived, stopped, unbegun};
use super::super::scenes::mockup;
use super::{draw, has, inside, key, press, texts};

type Check = Result<(), Box<dyn Error>>;

/// The reading column at its full width, and a pane wide enough for the side column too.
const READING: (f32, f32) = (780.0, 750.0);
const WIDE: (f32, f32) = (1200.0, 750.0);
const QUESTION: &str = "The lane holds two copies of src/lane.rs, one from each parent, and the tests name neither of them by path.\nWhich of the two should the report follow?";

fn live<'a>(tree: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    tree.iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn keyed(tree: &[ElementInfo], part: &str) -> usize {
    let ends = |e: &&ElementInfo| e.key.as_deref().is_some_and(|key| key.contains(part));
    tree.iter().filter(|e| !e.exiting).filter(ends).count()
}

/// The words of one cell of a child's row.
fn cell(tree: &[ElementInfo], id: &str, part: &str) -> Result<String, Box<dyn Error>> {
    let key = format!("chat-0.spawned.{id}.{part}");
    let found = live(tree, &key).and_then(|e| e.text.clone());
    found.ok_or_else(|| format!("no {key} in {}", texts(tree)).into())
}

/// The names of the children that have a row, top to bottom.
fn names(tree: &[ElementInfo]) -> Vec<String> {
    let named = |e: &&ElementInfo| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.contains(".spawned.") && key.ends_with(".name")
    };
    let mut rows: Vec<&ElementInfo> = tree.iter().filter(named).collect();
    rows.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
    rows.iter().filter_map(|e| e.text.clone()).collect()
}

/// What the app sends to Yi from here on, a line a request.
fn sent(rt: &mut Runtime<Win>) -> Result<Rc<RefCell<Vec<String>>>, Box<dyn Error>> {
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
fn one_child_is_a_plain_row_with_no_headline_header_or_frame() -> Check {
    // Two real recordings: a child that has not begun, and one in its first call.
    let rt = draw(unbegun, READING)?;
    let tree = rt.elements();
    assert_eq!(cell(&tree, "sub-cbcfaa6f", "name")?, "Sleeper");
    assert_eq!(cell(&tree, "sub-cbcfaa6f", "state")?, "Starting");
    let rt = draw(one, READING)?;
    let tree = rt.elements();
    assert_eq!(cell(&tree, "sub-655c3f0b", "name")?, "Asker");
    let now = cell(&tree, "sub-655c3f0b", "now")?;
    assert!(now.starts_with("Ipython r = await rlm.request"), "{now:?}");
    assert_eq!(cell(&tree, "sub-655c3f0b", "time")?, "14s");
    for part in [".headline", ".table-header", ".frame"] {
        assert_eq!(keyed(&tree, part), 0, "{part} over one child");
    }
    Ok(())
}

#[test]
fn a_child_the_reader_stopped_says_stopped_and_what_it_last_said() -> Check {
    let rt = draw(stopped, READING)?;
    let tree = rt.elements();
    assert_eq!(cell(&tree, "sub-cbcfaa6f", "state")?, "Stopped");
    assert_eq!(cell(&tree, "sub-cbcfaa6f", "now")?, "interrupted");
    assert_eq!(cell(&tree, "sub-cbcfaa6f", "time")?, "2s");
    assert!(live(&tree, "chat-0.spawned.sub-cbcfaa6f.stop").is_none());
    Ok(())
}

/// Dies with the step's Open in IPython under the child it started, where it reads as the
/// child's: the link belongs to its own row, above the children.
#[test]
fn the_ipython_link_sits_under_its_step_above_the_child_it_started() -> Check {
    let mut rt = draw(stopped, READING)?;
    let tree = rt.elements().into_iter();
    let mut cells = tree.filter(|e| e.label.as_deref() == Some("Open ipython"));
    let step = cells.find_map(|e| e.key).ok_or("no ipython step")?;
    press(&mut rt, &step)?;
    let tree = rt.elements();
    let top = |part: &str| {
        let found = tree
            .iter()
            .find(|e| !e.exiting && e.key.as_deref().is_some_and(|key| key.starts_with(part)));
        found
            .map(|e| e.rect[1])
            .ok_or(format!("no {part} in {}", texts(&tree)))
    };
    let link = top("chat-0.ipython.")?;
    let child = top("chat-0.spawned.sub-cbcfaa6f")?;
    assert!(
        link < child,
        "the link at {link} is under the child at {child}"
    );
    Ok(())
}

#[test]
fn two_children_get_the_headline_the_header_and_the_frame() -> Check {
    let two = |hub: &mut Hub| {
        let kids = [
            ("server", Kid::Working("src/server.rs")),
            ("tasks", Kid::Starting),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let rt = draw(two, READING)?;
    let tree = rt.elements();
    let table = format!("chat-0.agents.{CALL}");
    assert!(
        inside(&tree, &format!("{table}.headline"))?.starts_with("2 Agents"),
        "{}",
        texts(&tree)
    );
    let header = inside(&tree, &format!("{table}.table-header"))?;
    assert_eq!(header.trim(), "Name State Now Time");
    let frame = live(&tree, &format!("{table}.frame")).ok_or("no frame")?;
    let [_, top, _, tall] = frame.rect;
    for id in ["sub-000", "sub-001"] {
        let row = live(&tree, &format!("chat-0.spawned.{id}")).ok_or("no row")?;
        let within = row.rect[1] >= top && row.rect[1] + row.rect[3] <= top + tall + 0.5;
        assert!(within, "{id} is outside the frame: {:?}", row.rect);
    }
    let row = ["name", "now", "time"].map(|part| cell(&tree, "sub-000", part).ok());
    let said = ["Server", "Read src/server.rs", "1m 05s"].map(|said| Some(said.to_owned()));
    assert_eq!(row, said);
    Ok(())
}

#[test]
fn rows_are_ordered_by_need_and_then_as_they_were_started() -> Check {
    let mixed = |hub: &mut Hub| {
        let kids = [
            ("a-reads", Kid::Working("a.rs")),
            ("b-asks", Kid::Asks("Which?")),
            ("c-done", Kid::Done("Read it.")),
            ("d-starts", Kid::Starting),
            ("e-reads", Kid::Working("e.rs")),
            ("f-failed", Kid::Failed("provider error: 529")),
            ("g-stuck", Kid::Stuck("no call for 4m")),
            ("h-asks", Kid::Asks("Or that?")),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let rt = draw(mixed, READING)?;
    let order = [
        "B asks", "H asks", "F failed", "G stuck", "A reads", "E reads", "D starts", "C done",
    ];
    assert_eq!(names(&rt.elements()), order);
    Ok(())
}

fn readers(hub: &mut Hub, count: usize, asks: bool) {
    let mut kids = vec![("reader", Kid::Working("src/lib.rs")); count];
    if asks && let Some(first) = kids.first_mut() {
        *first = ("asker", Kid::Asks("Which?"));
    }
    family(hub, &kids, Some(CALL), 65_000);
}

#[test]
fn eight_children_all_have_rows_and_past_eight_the_calm_rest_are_counted_dots() -> Check {
    let rt = draw(|hub| readers(hub, 8, false), READING)?;
    let tree = rt.elements();
    assert_eq!(names(&tree).len(), 8, "{}", texts(&tree));
    assert_eq!(keyed(&tree, ".dot."), 0, "eight need no dots");
    assert!(!has(&tree, " more"), "nor a count of them");
    // Nine: the one that asks and three readers keep a row, as the shared reading splits them.
    let rt = draw(|hub| readers(hub, 9, true), READING)?;
    let tree = rt.elements();
    let rows = names(&tree);
    assert_eq!(rows, ["Asker", "Reader", "Reader", "Reader"]);
    assert_eq!(keyed(&tree, ".dot."), 5, "the other five are dots");
    let more = live(&tree, &format!("chat-0.agents.{CALL}.more")).ok_or("no count")?;
    assert_eq!(more.text.as_deref(), Some("5 more"));
    Ok(())
}

fn asking(hub: &mut Hub) {
    let kids = [
        ("reader", Kid::Working("src/lib.rs")),
        ("lane-audit", Kid::Asks(QUESTION)),
        ("ports", Kid::Asks("Which port?")),
    ];
    family(hub, &kids, Some(CALL), 65_000);
}

fn typed(rt: &mut Runtime<Win>, field: &str, words: &str) -> Check {
    press(rt, field)?;
    key(rt, Key::Text(words.into()), false);
    Ok(())
}

#[test]
fn an_asking_row_shows_its_whole_question_and_answer_sends_to_that_child() -> Check {
    let mut rt = draw(asking, (420.0, 750.0))?;
    let sent = sent(&mut rt)?;
    let tree = rt.elements();
    let row = "chat-0.spawned.sub-001";
    let question = live(&tree, &format!("{row}.question")).ok_or("no question")?;
    let whole = QUESTION.replace('\n', " ");
    let drawn = question.text.as_deref().map(|text| text.replace('\n', " "));
    assert_eq!(drawn.as_deref(), Some(whole.as_str()), "every word of it");
    assert!(
        question.rect[3] > 3.0 * 16.0,
        "wrapped, not cut: {:?}",
        question.rect
    );
    let [x, _, wide, _] = live(&tree, row).ok_or("no row")?.rect;
    let fits = question.rect[0] >= x && question.rect[0] + question.rect[2] <= x + wide + 0.5;
    assert!(fits, "inside its row: {:?}", question.rect);
    typed(&mut rt, &format!("{row}.answer"), "the newer one")?;
    press(&mut rt, &format!("{row}.answer.send"))?;
    let lines = sent.borrow();
    let answers: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("_yi/child_answer"))
        .collect();
    let [answer] = answers.as_slice() else {
        return Err(format!("one answer is sent: {lines:?}").into());
    };
    assert!(answer.contains(r#""childId":"sub-001""#), "{answer}");
    assert!(
        answer.contains(r#""questionId":"lane-audit-1""#),
        "{answer}"
    );
    assert!(answer.contains(r#""text":"the newer one""#), "{answer}");
    Ok(())
}

#[test]
fn a_second_asking_row_takes_the_answer_field_when_it_is_pressed() -> Check {
    let mut rt = draw(asking, READING)?;
    let sent = sent(&mut rt)?;
    typed(
        &mut rt,
        "chat-0.spawned.sub-001.answer",
        "meant for the first",
    )?;
    typed(&mut rt, "chat-0.spawned.sub-002.answer", "8443")?;
    key(&mut rt, Key::Enter, false);
    let lines = sent.borrow();
    let answer = lines.iter().find(|l| l.contains("_yi/child_answer"));
    let answer = answer.ok_or_else(|| format!("no answer sent: {lines:?}"))?;
    assert!(answer.contains(r#""childId":"sub-002""#), "{answer}");
    assert!(
        answer.contains(r#""text":"8443""#),
        "the first row's words stay behind: {answer}"
    );
    Ok(())
}

/// Dies with typed words moving to a child that began asking above their row: the field left
/// the row they were typed in, so its Answer sent nothing and the other row's would send them.
#[test]
fn typed_words_stay_with_their_row_when_another_child_starts_asking() -> Check {
    let one_asks = |hub: &mut Hub| {
        let kids = [
            ("reader", Kid::Working("src/lib.rs")),
            ("ports", Kid::Asks("Which port?")),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let mut rt = draw(one_asks, READING)?;
    let sent = sent(&mut rt)?;
    typed(&mut rt, "chat-0.spawned.sub-001.answer", "8443")?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let mut later = Kids {
            model: &mut hub.model,
            thread: THREAD,
            seq: 100,
            by: None,
            made: 0,
        };
        later.add("reader", Kid::Asks("Which file?"));
    }
    rt.invalidate();
    // The open turn grows to the second question over its own glide; Answer is pressed once
    // the turn holds it whole.
    for _ in 0..60 {
        rt.frame(0.016);
    }
    press(&mut rt, "chat-0.spawned.sub-001.answer.send")?;
    let lines = sent.borrow();
    let answers: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("_yi/child_answer"))
        .collect();
    let [answer] = answers.as_slice() else {
        return Err(format!("one answer is sent: {answers:?}").into());
    };
    assert!(answer.contains(r#""childId":"sub-001""#), "{answer}");
    assert!(answer.contains(r#""text":"8443""#), "{answer}");
    Ok(())
}

/// A finished turn is kept between frames, but not while a child it started still works:
/// that child's clock moves on under the turn after it.
#[test]
fn a_child_still_working_under_an_earlier_turn_keeps_its_clock() -> Check {
    let mut rt = draw(outlived, READING)?;
    assert!(
        has(&rt.elements(), "It is still on b.rs."),
        "no second turn"
    );
    let before = cell(&rt.elements(), "sub-000", "time")?;
    rt.update(|win: &mut Win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let later = Millis(hub.model.now.0.saturating_add(120_000));
            step(&mut hub.model, Msg::Tick(later));
        }
    });
    for _ in 0..3 {
        rt.frame(0.016);
    }
    let after = cell(&rt.elements(), "sub-000", "time")?;
    assert_ne!(before, after, "the child's clock stood still");
    Ok(())
}

#[test]
fn the_now_column_is_headed_result_once_every_child_has_ended() -> Check {
    let running = |hub: &mut Hub| {
        let kids = [("a", Kid::Done("Read it.")), ("b", Kid::Working("b.rs"))];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let over = |hub: &mut Hub| {
        let kids = [
            ("a", Kid::Done("Read it.")),
            ("b", Kid::Failed("provider error: 529")),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let header = format!("chat-0.agents.{CALL}.table-header");
    let rt = draw(running, READING)?;
    assert_eq!(
        inside(&rt.elements(), &header)?.trim(),
        "Name State Now Time"
    );
    let rt = draw(over, READING)?;
    assert_eq!(
        inside(&rt.elements(), &header)?.trim(),
        "Name State Result Time"
    );
    Ok(())
}

#[test]
fn the_side_column_counts_the_children_by_where_they_stand() -> Check {
    let mixed = |hub: &mut Hub| {
        let kids = [
            ("a", Kid::Working("a.rs")),
            ("b", Kid::Asks("Which?")),
            ("c", Kid::Done("Read it.")),
            ("d", Kid::Starting),
            ("e", Kid::Working("e.rs")),
            ("g", Kid::Stuck("no call for 4m")),
            ("h", Kid::Done("Read it.")),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let rt = draw(mixed, WIDE)?;
    let tree = rt.elements();
    let count = |slug: &str| {
        let key = format!("chat-0.environment.agents.{slug}");
        live(&tree, &key).map(|_| inside(&tree, &key))
    };
    let said = ["asks", "stuck", "working", "done"].map(|slug| count(slug).transpose());
    let said: Vec<Option<String>> = said.into_iter().collect::<Result<_, _>>()?;
    let said: Vec<&str> = said.iter().flatten().map(String::as_str).collect();
    // A child that has not begun counts as working.
    assert_eq!(said, ["Asks you 1", "Stuck 1", "Working 3", "Done 2"]);
    assert!(count("failed").is_none(), "no child failed, so no such row");
    assert_eq!(
        keyed(&tree, ".environment.child."),
        0,
        "no child is listed by name"
    );
    Ok(())
}

thread_local! {
    static RAN: RefCell<Vec<(CommandId, String)>> = const { RefCell::new(Vec::new()) };
}

fn record(_: &mut Win, _: &mut Tx, command: CommandId, target: &Target) -> bool {
    let aimed = match target {
        Target::Thing(address) => address.to_string(),
        Target::App | Target::Pane(_) => String::new(),
    };
    RAN.with_borrow_mut(|ran| ran.push((command, aimed)));
    true
}

#[test]
fn a_press_on_a_row_or_a_dot_runs_open_agent_chat_for_that_child() -> Check {
    let mut rt = draw(|hub| readers(hub, 9, true), READING)?;
    install(&mut *rt.state.hub.try_borrow_mut()?, &[OPEN], record);
    RAN.with_borrow_mut(Vec::clear);
    press(&mut rt, "chat-0.spawned.sub-001.name")?;
    press(&mut rt, &format!("chat-0.agents.{CALL}.dot.sub-007"))?;
    let thread = "yi://agent/rate-limit-uploads";
    let opened = [
        (OPEN, format!("{thread}/sub-001")),
        (OPEN, format!("{thread}/sub-007")),
    ];
    assert_eq!(RAN.with_borrow(Vec::clone), opened);
    Ok(())
}

#[test]
fn a_child_with_no_recorded_step_is_still_drawn() -> Check {
    let unrecorded = |hub: &mut Hub| {
        let kids = [
            ("server", Kid::Working("src/server.rs")),
            ("tasks", Kid::Starting),
        ];
        family(hub, &kids, None, 65_000);
    };
    let rt = draw(unrecorded, READING)?;
    let tree = rt.elements();
    let table = inside(&tree, "chat-0.agents.unrecorded")?;
    assert!(table.starts_with("2 Agents"), "{table:?}");
    assert_eq!(names(&tree), ["Server", "Tasks"]);
    // The mockup's one child is told of by an update alone: no trail names its step.
    let rt = draw(mockup, READING)?;
    assert_eq!(names(&rt.elements()), ["Tests · upload"]);
    Ok(())
}

#[test]
fn stop_shows_over_a_running_row_under_the_pointer_and_stops_that_child() -> Check {
    let two = |hub: &mut Hub| {
        let kids = [
            ("server", Kid::Working("src/server.rs")),
            ("tasks", Kid::Done("Read.")),
        ];
        family(hub, &kids, Some(CALL), 65_000);
    };
    let mut rt = draw(two, READING)?;
    let sent = sent(&mut rt)?;
    let stop = "chat-0.spawned.sub-000.stop";
    let shown = |rt: &Runtime<Win>| live(&rt.elements(), stop).map(|e| e.opacity);
    assert_eq!(
        shown(&rt),
        Some(0.0),
        "hidden until the pointer is on its row"
    );
    let tree = rt.elements();
    let [x, y, _, tall] = live(&tree, "chat-0.spawned.sub-000.name")
        .ok_or("no name")?
        .rect;
    rt.pointer_move(x + 4.0, y + tall / 2.0);
    for _ in 0..30 {
        rt.frame(0.016);
    }
    assert_eq!(shown(&rt), Some(1.0), "shown under the pointer");
    assert!(
        live(&tree, "chat-0.spawned.sub-001.stop").is_none(),
        "an ended child has none"
    );
    press(&mut rt, stop)?;
    let aborts = |l: &&String| l.contains("_yi/child_abort");
    assert_eq!(sent.borrow().iter().filter(aborts).count(), 0, "it asks");
    press(&mut rt, stop)?;
    let lines = sent.borrow();
    let aborts: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("_yi/child_abort"))
        .collect();
    let [abort] = aborts.as_slice() else {
        return Err(format!("one stop is sent: {lines:?}").into());
    };
    assert!(abort.contains(r#""childId":"sub-000""#), "{abort}");
    Ok(())
}
