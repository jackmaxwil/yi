//! What a user sees and does in the chat pane, drawn in process with no GPU.

use std::error::Error;

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
use yd_core::ids::WindowId;
use yd_core::pane::PaneKind;
use yd_ui::pane::{PaneCx, SCENE_PANE};
use yd_ui::win::{Hub, Win};

use super::{DEF, scenes};

mod agents;
mod ask;
mod composer;
mod page;
mod plan;
mod still;
mod tree;
mod work;
mod written;

pub(crate) fn root(win: &Win, cx: &mut rune::Cx<Win>) -> rune::El {
    let Ok(hub) = win.hub.try_borrow() else {
        return rune::col();
    };
    let pane = PaneCx {
        hub: &hub,
        pane: SCENE_PANE,
        focused: true,
        edits: Some(&win.edits),
    };
    (DEF.view)(&pane, cx)
}

pub(crate) fn draw(setup: fn(&mut Hub), size: (f32, f32)) -> Result<Runtime<Win>, Box<dyn Error>> {
    static DEFS: [&yd_ui::pane::PaneDef; 1] = [&DEF];
    let hub = Hub::new(&DEFS, Vec::new());
    setup(&mut *hub.try_borrow_mut()?);
    let mut rt = Runtime::new(Win::new(hub, WindowId(0)), root, size, Env::new(true, 1.0));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    Ok(rt)
}

fn texts(tree: &[ElementInfo]) -> String {
    let words: Vec<&str> = tree.iter().filter_map(|e| e.text.as_deref()).collect();
    words.join("\u{1}")
}

/// Whether a text or an accessible label shows `needle`, as the parity check reads them.
fn has(tree: &[ElementInfo], needle: &str) -> bool {
    let shows = |words: Option<&str>| words.is_some_and(|t| t.contains(needle));
    let live = tree.iter().filter(|e| !e.exiting);
    live.into_iter()
        .any(|e| shows(e.text.as_deref()) || shows(e.label.as_deref()))
}

fn settle(rt: &mut Runtime<Win>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

/// Clicks the first ask's card, so the keys go to it.
fn focus_card(rt: &mut Runtime<Win>, ask: &str) -> Result<(), Box<dyn Error>> {
    let key = format!("chat-0.asks.row.{ask}");
    let tree = rt.elements();
    let card = tree
        .iter()
        .find(|e| e.key.as_deref() == Some(key.as_str()))
        .ok_or("no card")?;
    let [x, y, _, _] = card.rect;
    rt.pointer_down(x + 4.0, y + 4.0);
    rt.pointer_up(x + 4.0, y + 4.0);
    rt.frame(0.016);
    Ok(())
}

fn key(rt: &mut Runtime<Win>, key: Key, cmd: bool) {
    let mods = Mods {
        cmd,
        logo: cmd,
        ..Mods::default()
    };
    rt.key(KeyEvent { key, mods });
    rt.frame(0.016);
}

fn answers(rt: &Runtime<Win>) -> Result<Vec<Option<String>>, Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    Ok(hub
        .model
        .wire
        .asks
        .iter()
        .map(|a| a.answer.clone())
        .collect())
}

#[test]
fn the_mockup_conversation_reads_as_the_record_says() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::mockup, (336.0, 750.0))?;
    let tree = rt.elements();
    for line in [
        "you · 17:57:58 · 3 files in context",
        "84 lines",
        "3 matches",
        "+6 −1",
        "Opus 5.5 · 17:58:01 · 3.4 s · 612 tokens · 2 files changed",
        "writing · 38 tokens a second · held for your approval",
        "0:42",
        "1 of 2",
        "in ~/atlas-api · sandbox on · no network · writes nothing · about 20 s",
        "Reply, @ a file, / a command",
    ] {
        assert!(
            has(&tree, line),
            "{line:?} is not drawn in: {}",
            texts(&tree)
        );
    }
    // The record's `Opus 5.5 · High`: the model chip names the model, its effort a fainter mark.
    let chip = inside(&tree, "chat-0.composer.model")?;
    assert_eq!(
        chip, "Opus 5.5 High",
        "the model and its effort, on the chip"
    );
    let edit = tree.iter().any(|e| e.text.as_deref() == Some("Edit"));
    assert!(!edit, "Edit is drawn though the server has no such option");
    Ok(())
}

#[test]
fn the_card_is_three_rows_91_tall_at_320() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::mockup, (336.0, 750.0))?;
    let tree = rt.elements();
    let card = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.asks.row.perm-1"))
        .ok_or("no card for the first ask")?;
    assert!(
        (card.rect[2] - 320.0).abs() <= 1.0,
        "card width {}",
        card.rect[2]
    );
    // The record's 91 holds a one-line scope; a scope too long for it wraps rather than cut.
    let scope = tree.iter().find(|e| {
        let said = e.text.as_deref().unwrap_or_default();
        !e.exiting && said.starts_with("in ~/atlas-api")
    });
    let more = scope.map_or(0.0, |scope| scope.rect[3] - 13.0);
    assert!(
        (card.rect[3] - more - 91.0).abs() <= 1.0,
        "card height {} less {more} of wrapped scope (record 3.5.3: 91 in a pane)",
        card.rect[3]
    );
    Ok(())
}

#[test]
fn return_runs_the_shown_ask_and_the_next_one_shows() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::mockup, (336.0, 750.0))?;
    focus_card(&mut rt, "perm-1")?;
    key(&mut rt, Key::Enter, false);
    assert_eq!(answers(&rt)?, [Some("allow_once".to_owned()), None]);
    let tree = rt.elements();
    let next = tree
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some("chat-0.asks.row.perm-2"));
    assert!(
        next && !has(&tree, "1 of 2"),
        "the queue does not move on: {}",
        texts(&tree)
    );
    Ok(())
}

#[test]
fn cmd_return_always_allows_and_escape_denies() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::mockup, (336.0, 750.0))?;
    focus_card(&mut rt, "perm-1")?;
    key(&mut rt, Key::Enter, true);
    focus_card(&mut rt, "perm-2")?;
    key(&mut rt, Key::Escape, false);
    let want = [
        Some("allow_always".to_owned()),
        Some("reject_once".to_owned()),
    ];
    assert_eq!(answers(&rt)?, want);
    Ok(())
}

#[test]
fn the_queue_shows_its_second_ask() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::queue, (336.0, 750.0))?;
    assert!(has(&rt.elements(), "2 of 2"), "the second ask is not shown");
    focus_card(&mut rt, "perm-2")?;
    key(&mut rt, Key::Enter, false);
    assert_eq!(answers(&rt)?, [None, Some("allow_once".to_owned())]);
    Ok(())
}

#[test]
fn an_allowed_ask_folds_into_its_step() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::allowed, (600.0, 600.0))?;
    let tree = rt.elements();
    assert!(has(&tree, "echo one > one.txt"), "the step is missing");
    // The recording answers at once: nobody waited, so no receipt says so.
    assert!(!has(&tree, "Allowed"), "{}", texts(&tree));
    assert!(
        !has(&tree, "Run a command"),
        "the answered card is still drawn"
    );
    Ok(())
}

#[test]
fn a_streaming_answer_says_it_is_writing() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::streaming, (600.0, 600.0))?;
    assert!(has(&rt.elements(), "writing"), "no writing line");
    Ok(())
}

#[test]
fn an_empty_pane_still_offers_the_composer() -> Result<(), Box<dyn Error>> {
    let rt = draw(|_| {}, (336.0, 600.0))?;
    assert!(has(&rt.elements(), "Reply, @ a file, / a command"));
    let _ = PaneKind::Chat;
    Ok(())
}

/// A thread with one ask whose options go past the three this app has commands for.
fn wide_ask(hub: &mut Hub) {
    scenes::streaming(hub);
    let Some(thread) = hub.model.wire.listed().first().map(|t| t.id.clone()) else {
        return;
    };
    let option = |id: &str, name: &str, kind: &str| {
        format!(r#"{{"optionId":"{id}","name":"{name}","kind":"{kind}"}}"#)
    };
    let options = [
        option("allow_once", "Allow once", "allow_once"),
        option("never", "Never for this tool", "reject_always"),
        option("ask-lead", "Ask the lead", "escalate"),
    ];
    let ask = format!(
        r#"{{"jsonrpc":"2.0","id":"perm-wide","method":"session/request_permission","params":{{"sessionId":"{thread}","title":"deploy requires permission","options":[{}]}}}}"#,
        options.join(",")
    );
    let line = yd_core::wire::event::WireEvent::Line(ask);
    yd_core::msg::step(&mut hub.model, yd_core::msg::Msg::Wire(line));
}

#[test]
fn every_option_the_server_offers_has_a_button_that_answers_with_it() -> Result<(), Box<dyn Error>>
{
    let mut rt = draw(wide_ask, (336.0, 750.0))?;
    let tree = rt.elements();
    for word in ["Allow once", "Never for this tool", "Ask the lead"] {
        assert!(
            has(&tree, word),
            "no button says {word:?}: {}",
            texts(&tree)
        );
    }
    let key = "chat-0.asks.row.perm-wide.option.ask-lead";
    let button = tree.iter().find(|e| e.key.as_deref() == Some(key));
    let [x, y, w, h] = button
        .ok_or("an option of a kind this app lacks has no button")?
        .rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.016);
    assert_eq!(answers(&rt)?, [Some("ask-lead".to_owned())]);
    Ok(())
}

#[test]
fn pressing_the_file_a_step_names_opens_it_in_the_code_viewer() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::mockup, (336.0, 750.0))?;
    let tree = rt.elements();
    let named = |e: &&ElementInfo| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.contains(".step.") && key.ends_with(".path")
    };
    let step = tree.iter().find(named).ok_or("no step names a file")?;
    let (path, [x, y, w, h]) = (step.text.clone().ok_or("no path")?, step.rect);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.016);
    let hub = rt.state.hub.try_borrow()?;
    let open = hub.model.tables.get(yd_core::feed::OPEN_FILES);
    let tab = open.and_then(|open| open.find(&yd_core::ids::RowId::new(format!("file:{path}"))));
    assert!(tab.is_some(), "{path} has no tab in the code viewer");
    Ok(())
}

#[test]
fn a_tap_focuses_the_composer_and_what_is_typed_shows_and_sends() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::queue, (336.0, 750.0))?;
    let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&sent);
    rt.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let yd_core::msg::Effect::Wire(request) = effect {
            log.borrow_mut().push(request.line);
        }
    });
    let tree = rt.elements();
    let field = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.composer.input"));
    let [x, y, w, h] = field.ok_or("no composer field")?.rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.016);
    key(&mut rt, Key::Text("run the command".into()), false);
    assert!(
        has(&rt.elements(), "run the command"),
        "the words typed show"
    );
    key(&mut rt, Key::Enter, false);
    let lines = sent.borrow();
    let prompt =
        |line: &String| line.contains("session/prompt") && line.contains("run the command");
    // The scene's thread waits on an ask, so the prompt waits its turn and says so.
    let queued = has(&rt.elements(), "queued · run the command");
    assert!(lines.iter().any(prompt) || queued, "{lines:?}");
    drop(lines);
    let tree = rt.elements();
    let field = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.composer.input"));
    let words = field.and_then(|e| e.text.as_deref());
    assert_eq!(words, Some(""), "and the box is empty again");
    Ok(())
}

/// Two thousand turns: the pane opens at the newest answer, a reader who scrolls up is offered
/// the way back, and the first turn is drawn open where the scroll reaches it.
#[test]
fn a_two_thousand_turn_thread_opens_at_its_tail_and_scrolls() -> Result<(), Box<dyn Error>> {
    let built = std::time::Instant::now();
    let mut rt = draw(|hub| scenes::long(hub, 2_000), (336.0, 700.0))?;
    let opened = built.elapsed().as_secs_f64() * 1000.0;
    println!("2,000 turns: built and first drawn in {opened:.1} ms");
    let tree = rt.elements();
    assert!(
        !has(&tree, "Question 0"),
        "the first turn is laid out with the window far from it"
    );
    let view = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.conversation"))
        .ok_or("no conversation")?
        .rect;
    let newest = tree
        .iter()
        .find(|e| !e.exiting && e.text.as_deref() == Some("Answer 1999"))
        .ok_or("the newest answer is not drawn")?
        .rect;
    assert!(
        newest[1] >= view[1] && newest[1] + newest[3] <= view[1] + view[3],
        "the newest answer is out of view: {newest:?} in {view:?}"
    );
    rt.wheel_xy(100.0, 200.0, 0.0, 2_000.0);
    for _ in 0..8 {
        rt.frame(0.016);
    }
    assert!(
        has(&rt.elements(), "Jump to latest"),
        "scrolled up, no way back"
    );
    rt.update(|_, tx| tx.scroll_into_view("chat-0.turns.1".to_owned()));
    for _ in 0..8 {
        rt.frame(0.016);
    }
    let tree = rt.elements();
    assert!(
        has(&tree, "Question 0") && has(&tree, "Answer 0"),
        "the first turn is not drawn open: {}",
        texts(&tree)
    );
    Ok(())
}

/// Pick mode and the right-click menu ask the pane what an element stands for.
fn found(rt: &Runtime<Win>, key: &str) -> Result<Option<(String, String)>, Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    let thing = yd_ui::overlay::pick::thing_at(&hub, key);
    Ok(thing.map(|thing| (thing.address.to_string(), thing.label)))
}

/// A recorded turn from a real server: its messages are stored entries, as after a resume.
fn recorded(hub: &mut Hub) {
    let turn = include_str!("../../../../../fixtures/wire/approval-allow.jsonl");
    let _ = yd_core::wire::replay::play(&mut hub.model, turn);
}

#[test]
fn a_prompt_an_answer_and_a_tool_step_are_things_pick_mode_can_attach() -> Result<(), Box<dyn Error>>
{
    let rt = draw(recorded, (336.0, 750.0))?;
    let tree = rt.elements();
    let keyed = |ends: &str| {
        let keys = tree.iter().filter_map(|e| e.key.as_deref());
        let hit = keys
            .filter(|key| key.ends_with(ends))
            .map(str::to_owned)
            .next();
        hit.ok_or_else(|| format!("nothing keyed {ends} in {}", texts(&tree)))
    };
    let (bubble, answer) = (keyed(".bubble")?, keyed(".answer")?);
    let step = tree.iter().filter_map(|e| e.key.as_deref());
    let step = step.filter(|key| key.contains(".step.") && !key.ends_with(".path"));
    let step = step.map(str::to_owned).next().ok_or("no step drawn")?;
    let (prompt, _) = found(&rt, &bubble)?.ok_or("a prompt is no thing")?;
    assert!(prompt.starts_with("yi://message/"), "{prompt}");
    let (said, _) = found(&rt, &answer)?.ok_or("an answer is no thing")?;
    assert!(said.starts_with("yi://answer/"), "{said}");
    let (ran, label) = found(&rt, &step)?.ok_or("a step is no thing")?;
    let call = step
        .rsplit_once(".step.")
        .map(|(_, id)| id)
        .unwrap_or_default();
    assert!(
        ran.starts_with("yi://step/") && ran.ends_with(call),
        "{ran}"
    );
    assert!(label.starts_with("step · "), "{label}");
    assert_eq!(
        found(&rt, "chat-0.composer")?,
        None,
        "the composer is no thing"
    );
    Ok(())
}

/// Where the command and the first button of the first ask's card are drawn.
fn command_and_run(rt: &Runtime<Win>) -> Result<([f32; 4], [f32; 4]), Box<dyn Error>> {
    let tree = rt.elements();
    let rect = |key: &str| {
        let hit = tree.iter().find(|e| e.key.as_deref() == Some(key));
        hit.map(|e| e.rect).ok_or_else(|| format!("no {key}"))
    };
    let command = rect("chat-0.asks.row.perm-1.command")?;
    Ok((command, rect("chat-0.asks.row.perm-1.approval.allow")?))
}

/// The mockup's rule (its `flex-wrap` row): the buttons sit beside the command while both
/// fit, and under it in a narrow pane; the command never squeezes below 150.
#[test]
fn the_cards_buttons_sit_beside_the_command_only_where_both_fit() -> Result<(), Box<dyn Error>> {
    let (command, run) = command_and_run(&draw(scenes::mockup, (336.0, 750.0))?)?;
    assert!(
        run[1] > command[1] + command[3] - 1.0,
        "narrow: {command:?} {run:?}"
    );
    assert!(
        (command[2] - 302.0).abs() <= 1.0,
        "the command fills its line: {command:?}"
    );
    let (command, run) = command_and_run(&draw(scenes::mockup, (720.0, 750.0))?)?;
    let beside = run[0] >= command[0] + command[2] && run[1] < command[1] + command[3];
    assert!(beside, "wide: command {command:?}, Run {run:?}");
    assert!(command[2] >= 150.0, "{command:?}");
    Ok(())
}

/// Record 3.4.3: tool rows are 20 high, one under the next; the conversation's 8 point gap
/// is between what is said, not between the steps of one piece of work.
#[test]
fn tool_rows_sit_one_under_the_next_with_no_gap() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::mockup, (336.0, 750.0))?;
    let tree = rt.elements();
    let step = |id: &str| {
        let key = format!("chat-0.step.{id}");
        let hit = tree.iter().find(|e| e.key.as_deref() == Some(key.as_str()));
        hit.map(|e| e.rect).ok_or(format!("no {key}"))
    };
    let tops = [
        step("c1")?[1],
        step("c2")?[1],
        step("c3")?[1],
        step("c4")?[1],
    ];
    for pair in tops.windows(2) {
        let apart = pair.get(1).zip(pair.first()).map(|(b, a)| b - a);
        assert_eq!(apart, Some(20.0), "{tops:?}");
    }
    Ok(())
}

/// The words drawn inside the element keyed `key`, top to bottom and left to right.
fn inside(tree: &[ElementInfo], key: &str) -> Result<String, Box<dyn Error>> {
    let live = tree.iter().filter(|e| !e.exiting);
    let mut live = live.collect::<Vec<_>>();
    let outer = live.iter().find(|e| e.key.as_deref() == Some(key));
    let [x, y, w, h] = outer
        .ok_or_else(|| format!("no {key} in {}", texts(tree)))?
        .rect;
    let within = |r: [f32; 4]| {
        r[0] >= x - 0.5 && r[1] >= y - 0.5 && r[0] < x + w && r[1] + r[3] <= y + h + 0.5
    };
    live.retain(|e| e.text.is_some() && within(e.rect));
    live.sort_by(|a, b| {
        (a.rect[1], a.rect[0])
            .partial_cmp(&(b.rect[1], b.rect[0]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let words: Vec<&str> = live.iter().filter_map(|e| e.text.as_deref()).collect();
    Ok(words.join(" "))
}

fn press(rt: &mut Runtime<Win>, key: &str) -> Result<(), Box<dyn Error>> {
    let tree = rt.elements();
    let hit = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    let [x, y, w, h] = hit
        .ok_or_else(|| format!("no {key} in {}", texts(&tree)))?
        .rect;
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    for _ in 0..3 {
        rt.frame(0.016);
    }
    Ok(())
}

/// An earlier turn is drawn whole under its line, and a press on the line folds it to it.
#[test]
fn a_finished_turn_shows_under_what_it_asked_and_folds_on_a_press() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::dogfood, (336.0, 750.0))?;
    let line = inside(&rt.elements(), "chat-0.turn.1")?;
    assert!(
        line.contains("What does this project do?") && line.contains("26.0 s"),
        "the line says {line:?}"
    );
    assert!(
        has(&rt.elements(), "Tally sums CSV text."),
        "an earlier turn shows its answer"
    );
    press(&mut rt, "chat-0.turn.1")?;
    assert!(
        !has(&rt.elements(), "Tally sums CSV text."),
        "a press folds the turn to its line"
    );
    press(&mut rt, "chat-0.turn.1")?;
    assert!(
        has(&rt.elements(), "Tally sums CSV text."),
        "a second press opens it again"
    );
    Ok(())
}

#[test]
fn a_step_held_by_its_ask_says_it_waits_for_you() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::dogfood, (336.0, 750.0))?;
    let step = inside(&rt.elements(), "chat-0.step.e1")?;
    assert!(
        step.contains("waiting for you")
            && step.contains("src/main.rs")
            && !step.contains("running"),
        "{step:?}"
    );
    Ok(())
}

#[test]
fn the_edit_card_names_the_file_it_changes_and_by_how_much() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::dogfood, (336.0, 750.0))?;
    let well = inside(&rt.elements(), "chat-0.asks.row.perm-e1.command")?;
    assert!(well == "src/main.rs +2 −1", "the card says {well:?}");
    Ok(())
}

#[test]
fn a_long_command_and_its_folder_are_drawn_whole() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::commanding, (270.0, 750.0))?;
    let tree = rt.elements();
    let well = by(&tree, "chat-0.asks.row.perm-b1.command")?;
    let whole = format!("$ {}", scenes::LONG);
    let mut words = tree
        .iter()
        .filter(|e| e.text.as_deref() == Some(whole.as_str()));
    let text = words.next().ok_or("the whole command is not drawn")?;
    assert!(
        text.rect[3] > 30.0 && text.rect[0] + text.rect[2] <= well[0] + well[2] + 0.5,
        "it wraps inside the well: {:?} in {well:?}",
        text.rect
    );
    let scope = tree.iter().find(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.starts_with("in /w/tally"))
    });
    let scope = scope.ok_or("no folder line")?;
    assert!(scope.rect[0] + scope.rect[2] <= 270.0, "{:?}", scope.rect);
    Ok(())
}

fn by(tree: &[ElementInfo], key: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let hit = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    Ok(hit.ok_or_else(|| format!("no {key}"))?.rect)
}

/// The eight-pane layout gives chat about 270 points: nothing a person presses is cut.
#[test]
fn no_button_of_the_card_or_the_composer_is_cut_in_a_narrow_pane() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::dogfood, (270.0, 750.0))?;
    let tree = rt.elements();
    let card = "chat-0.asks.row.perm-e1.";
    let pressed = tree.iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting
            && (key.starts_with(card) && !key.ends_with(".command")
                || key == "chat-0.composer.send")
    });
    let mut seen = 0;
    for e in pressed {
        seen += 1;
        assert!(
            e.rect[0] + e.rect[2] <= 270.0 + 0.5,
            "{:?} is cut: {:?}",
            e.key,
            e.rect
        );
    }
    assert!(seen >= 4, "the three answers and send are drawn");
    Ok(())
}

/// Dies with a refusal, a spend alert and an advisor's hold absent from the chat, a finished
/// child drawn as the user's own words, and every notice `INFO` in the logs.
#[test]
fn a_notice_is_a_row_of_its_kind_and_words_to_the_model_fold() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::notices, (760.0, 900.0))?;
    let tree = rt.elements();
    let row = |kind: &str| {
        let rows = tree.iter().filter(|e| !e.exiting);
        let mut labels = rows.filter_map(|e| e.label.as_deref());
        labels
            .find(|label| label.starts_with(kind))
            .map(str::to_owned)
    };
    let refused = row("Refused").ok_or_else(|| texts(&tree))?;
    assert!(refused.contains("the session could not start") && refused.contains("lane"));
    assert!(!refused.contains("[refusal:"), "{refused}");
    let warned = row("Warning").ok_or_else(|| texts(&tree))?;
    assert!(warned.contains("spend this session $57.13"), "{warned}");
    let held = row("Needs you").ok_or_else(|| texts(&tree))?;
    assert!(
        held.contains("pending bash call is irreversible."),
        "{held}"
    );
    let note = row("Note").ok_or_else(|| texts(&tree))?;
    assert!(
        note.contains("[subagent scout (01a2f3c9) finished]"),
        "{note}"
    );
    assert!(has(&tree, "3 messages to the model"), "{}", texts(&tree));
    assert!(!has(&tree, "Relevant: skill://plan"), "folded until opened");
    let fold = tree.iter().find(|e| {
        e.label
            .as_deref()
            .is_some_and(|l| l.starts_with("Open 3 messages"))
    });
    let [x, y, _, _] = fold.ok_or("no fold")?.rect;
    rt.pointer_down(x + 4.0, y + 4.0);
    rt.pointer_up(x + 4.0, y + 4.0);
    rt.frame(0.016);
    assert!(has(&rt.elements(), "Relevant: skill://plan"), "opened");
    let hub = rt.state.hub.try_borrow()?;
    let thread = hub.model.wire.threads.values().next();
    let logged = crate::logs::pane::wire::lines(&hub.model, thread);
    let level = |needle: &str| {
        let said =
            |row: &&yd_core::row::Row| row.words("message").is_some_and(|m| m.contains(needle));
        logged.iter().find(said).and_then(|row| row.words("level"))
    };
    let levels = ["could not start", "$57.13", "scout", "skill://plan"].map(level);
    assert_eq!(levels, ["ERROR", "WARN", "INFO", "DEBUG"].map(Some));
    Ok(())
}

#[test]
fn a_stopped_turn_says_so_and_its_command_says_why_it_ended() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::stopped, (336.0, 750.0))?;
    let tree = rt.elements();
    assert!(
        has(&tree, "Stopped"),
        "no trace of the stop: {}",
        texts(&tree)
    );
    let step = inside(&tree, "chat-0.step.b1")?;
    assert!(
        step.contains("stopped with the turn") && !step.contains("[command aborted]"),
        "{step:?}"
    );
    Ok(())
}

/// Dies with the answer drawn twice: once beside the `answer` call that ended the turn, and
/// again as the reply the host appends with the same words.
#[test]
fn an_answer_written_beside_its_call_is_drawn_once() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::answered_beside, (336.0, 750.0))?;
    let tree = rt.elements();
    let live = tree.iter().filter(|e| !e.exiting);
    let four = live.filter(|e| e.text.as_deref() == Some("Four.")).count();
    assert_eq!(four, 1, "drawn: {}", texts(&tree));
    assert!(
        has(&tree, "39 tokens"),
        "the reply keeps its usage: {}",
        texts(&tree)
    );
    Ok(())
}

/// Dies with the answer drawn as a tool card: its row, its arguments as JSON and "Answer
/// delivered", where the TUI draws the answer as the reply it is.
#[test]
fn an_answer_is_the_reply_and_draws_no_card() -> Result<(), Box<dyn Error>> {
    for (scene, said) in [
        (scenes::answered_beside as fn(&mut Hub), vec!["Four."]),
        (scenes::answered_apart, vec!["Adding the two.", "Four."]),
    ] {
        let rt = draw(scene, (336.0, 750.0))?;
        let tree = rt.elements();
        let live: Vec<_> = tree.iter().filter(|e| !e.exiting).collect();
        let prose: Vec<&str> = live
            .iter()
            .filter_map(|e| e.text.as_deref())
            .filter(|t| said.contains(t))
            .collect();
        assert_eq!(
            prose,
            said,
            "the reply, once and in order: {}",
            texts(&tree)
        );
        let card = live.iter().any(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("Answer delivered") || t == "answer")
        });
        assert!(!card, "no card: {}", texts(&tree));
    }
    Ok(())
}

/// The two-turn dogfood session in a finger's theme, as a phone draws it.
fn phone_dogfood(hub: &mut Hub) {
    scenes::dogfood(hub);
    hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
}

/// Dies with "Only for this sessionReply with one word" in the bubble: a prompt stored as two text
/// parts reads as two lines.
#[test]
fn a_prompt_stored_in_two_parts_reads_as_two_lines() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::asked_in_parts, (700.0, 750.0))?;
    let words = texts(&rt.elements());
    assert!(
        words.contains("Only for this session\nReply with one word: what is 1+1?"),
        "{words:?}"
    );
    Ok(())
}

/// [`phone_dogfood`] whose server names the reply's model with a build number after it.
fn phone_dated(hub: &mut Hub) {
    phone_dogfood(hub);
    let choices = hub
        .model
        .wire
        .threads
        .values_mut()
        .flat_map(|t| t.options.iter_mut());
    for choice in choices.flat_map(|option| option.options.iter_mut()) {
        if choice.value == "anthropic/claude-opus-5-5" {
            choice.name = "Anthropic · Claude Opus 5.5 0815".to_owned();
        }
    }
}

/// Dies with "Claude Opus 5.5 0815" in a reply's line: the line names the model as the composer
/// does, without the build number.
#[test]
fn a_replys_line_names_its_model_without_the_build() -> Result<(), Box<dyn Error>> {
    let rt = draw(phone_dated, (336.0, 750.0))?;
    let tree = rt.elements();
    let said = tree.iter().filter_map(|e| e.description.as_deref());
    let line = said
        .into_iter()
        .find(|d| d.contains("17:40:38"))
        .ok_or("no reply line")?;
    assert!(line.starts_with("Anthropic · Claude Opus 5.5 · "), "{line}");
    Ok(())
}

/// Dies with "▾ Turn 1 · What does this project do? · 26.0 s" over the first turn on a phone:
/// a phone reads a conversation whole, with nothing to fold.
#[test]
fn a_phone_draws_every_turn_open_with_no_turn_line() -> Result<(), Box<dyn Error>> {
    let rt = draw(phone_dogfood, (336.0, 750.0))?;
    let tree = rt.elements();
    let lines = tree
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text.as_deref());
    let turn_lines: Vec<&str> = lines.filter(|t| t.starts_with("Turn ")).collect();
    assert!(turn_lines.is_empty(), "{turn_lines:?}");
    assert!(has(&tree, "Tally sums CSV text."), "the first turn is open");
    Ok(())
}

/// Dies with "you · 17:40:12" under the person's bubble and the model, time and usage under the
/// reply on a phone: a tap on a message shows its line, a second tap or one elsewhere hides it.
#[test]
fn a_phone_shows_a_messages_line_only_when_it_is_tapped() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(phone_dogfood, (336.0, 750.0))?;
    let lines = |rt: &Runtime<Win>| -> Vec<String> {
        let tree = rt.elements();
        let live = tree.iter().filter(|e| !e.exiting && e.opacity > 0.0);
        let meta = live.filter_map(|e| e.text.clone());
        meta.filter(|t| t.starts_with("you") || t.contains("17:40:38"))
            .collect()
    };
    assert_eq!(lines(&rt), Vec::<String>::new(), "no line until a tap");
    let tree = rt.elements();
    let reply = tree.iter().find(|e| {
        e.description
            .as_deref()
            .is_some_and(|d| d.contains("17:40:38"))
    });
    let [x, y, w, h] = reply
        .ok_or("no reply that says its line to a screen reader")?
        .rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let shown = lines(&rt);
    assert_eq!(shown.len(), 1, "the reply's line: {shown:?}");
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert_eq!(lines(&rt), Vec::<String>::new(), "a second tap hides it");
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let tree = rt.elements();
    let meta = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.ends_with(".meta")));
    let [mx, my, mw, mh] = meta.ok_or("the line a tap shows")?.rect;
    rt.pointer_down(mx + mw / 2.0, my + mh / 2.0);
    rt.pointer_up(mx + mw / 2.0, my + mh / 2.0);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert_eq!(
        lines(&rt),
        Vec::<String>::new(),
        "a tap off the message hides it"
    );
    Ok(())
}

/// [`phone_dogfood`] with the server's rewriter on, so the composer can improve a draft.
fn phone_improving(hub: &mut Hub) {
    phone_dogfood(hub);
    let thread = hub.model.wire.threads.values_mut().next();
    if let Some(thread) = thread {
        thread.rewriter = Some(yd_core::reduce::threads::RewriteLength::Medium);
    }
}

/// Dies with the model chip and the improve line around a phone's box: its row is the plus, the
/// box and Send, centred on one line, with Send's mark in the middle of its button.
#[test]
fn a_phones_composer_is_plus_box_and_send_on_one_line() -> Result<(), Box<dyn Error>> {
    let rt = draw(phone_improving, (336.0, 750.0))?;
    let tree = rt.elements();
    let at = |key: &str| {
        let found = tree
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key));
        found.map(|e| e.rect).ok_or(format!("no {key}"))
    };
    let middle = |[_, y, _, h]: [f32; 4]| y + h / 2.0;
    let (plus, field, send) = (
        at("chat-0.composer.plus")?,
        at("chat-0.composer.input")?,
        at("chat-0.composer.send")?,
    );
    assert!(
        (middle(plus) - middle(field)).abs() < 1.0,
        "{plus:?} {field:?}"
    );
    assert!(
        (middle(send) - middle(field)).abs() < 1.0,
        "{send:?} {field:?}"
    );
    assert!(
        at("chat-0.composer.model").is_err(),
        "the model is in the plus menu"
    );
    assert!(!has(&tree, "improve:"), "improve is in the plus menu");
    let inside = tree.iter().filter(|e| {
        e.parent.is_some_and(|p| {
            tree.get(p)
                .is_some_and(|p| p.key.as_deref() == Some("chat-0.composer.send"))
        })
    });
    for mark in inside {
        let [x, y, w, h] = mark.rect;
        let [bx, by, bw, bh] = send;
        assert!(
            (x + w / 2.0 - (bx + bw / 2.0)).abs() < 0.6,
            "Send's mark off centre: {x} {w} in {bx} {bw}"
        );
        assert!(
            (y + h / 2.0 - (by + bh / 2.0)).abs() < 0.6,
            "Send's mark off centre: {y} {h} in {by} {bh}"
        );
    }
    Ok(())
}

/// Dies with no Model or Improve in a phone's plus menu once they left the composer's row.
#[test]
fn a_phones_plus_menu_holds_the_model_and_improve() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(phone_improving, (336.0, 750.0))?;
    let tree = rt.elements();
    let plus = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.composer.plus"));
    let [x, y, w, h] = plus.ok_or("no plus")?.rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.016);
    type Rows = Vec<(String, String, bool)>;
    let entries = |rt: &rune::Runtime<Win>| -> Result<Rows, Box<dyn Error>> {
        let menu = rt.popup_menu().ok_or("no menu open")?;
        let items = menu.entries().iter().filter_map(|entry| match entry {
            rune::PopupEntry::Item(item) => Some((
                item.id().to_owned(),
                item.title().to_owned(),
                item.is_checked(),
            )),
            _ => None,
        });
        Ok(items.collect())
    };
    let items = entries(&rt)?;
    let model = items.iter().find(|(id, ..)| id == "picker.model");
    let (_, title, _) = model.ok_or(format!("no model item: {items:?}"))?;
    assert!(title.starts_with("Model"), "{title}");
    let row = items.iter().find(|(id, ..)| id == "go.improve");
    let (_, said, _) = row.ok_or(format!("no Improve row: {items:?}"))?;
    assert_eq!(
        said, "Improve · Medium ›",
        "the length in force, on one row"
    );
    rt.resolve_popup(Some("go.improve"))?;
    rt.frame(0.016);
    let items = entries(&rt)?;
    let improve: Vec<_> = items
        .iter()
        .filter(|(id, ..)| id.starts_with("improve="))
        .collect();
    let picked: Vec<&str> = improve
        .iter()
        .filter(|(.., on)| *on)
        .map(|(_, t, _)| t.as_str())
        .collect();
    assert_eq!(improve.len(), 4, "{items:?}");
    assert_eq!(picked, ["Medium"], "the current length is marked");
    rt.resolve_popup(Some("back"))?;
    rt.frame(0.016);
    rt.resolve_popup(Some("picker.model"))?;
    rt.frame(0.016);
    assert!(rt.popup_menu().is_some(), "Model opens the model picker");
    Ok(())
}

/// Dies with a prompt sent to an idle thread reading "queued · …" until the server shows it
/// took it, a second on a phone while the session's worker starts: the words are the person's.
#[test]
fn a_prompt_to_an_idle_thread_shows_as_the_users_words_at_once() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::answered_beside, (336.0, 750.0))?;
    let tree = rt.elements();
    let field = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.composer.input"));
    let [x, y, w, h] = field.ok_or("no composer field")?.rect;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(0.016);
    key(&mut rt, Key::Text("and five?".into()), false);
    key(&mut rt, Key::Enter, false);
    rt.frame(0.016);
    let tree = rt.elements();
    assert!(!has(&tree, "queued"), "drawn: {}", texts(&tree));
    let live = tree.iter().filter(|e| !e.exiting);
    let said = live
        .filter(|e| e.text.as_deref() == Some("and five?"))
        .count();
    assert_eq!(said, 1, "the words, once: {}", texts(&tree));
    Ok(())
}

/// Dies with a message's time read in UTC on a phone eight hours from it: an app that keeps
/// local time draws each clock on the device's own zone.
#[test]
fn a_message_time_reads_on_the_local_clock() -> Result<(), Box<dyn Error>> {
    let local = |hub: &mut Hub| {
        scenes::answered_beside(hub);
        hub.model.local_time = true;
    };
    let rt = draw(local, (336.0, 750.0))?;
    // The scene's prompt is stepped in at 17:57:58 UTC on the mockup's day.
    let at = rune::LocalTime::at(1_794_679_078_000);
    let said = format!("you · {:02}:{:02}:{:02}", at.hour, at.minute, at.second);
    assert!(
        has(&rt.elements(), &said),
        "{said} in {}",
        texts(&rt.elements())
    );
    Ok(())
}

/// Dies with a reply of "6." drawn as an empty sixth item of a list: a number pushed in from
/// the margin and read out as a list, where the model wrote one word.
#[test]
fn a_bare_number_and_full_stop_is_drawn_as_words_not_a_list() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::bare_number, (336.0, 750.0))?;
    let shown = rt.elements();
    let said = shown
        .iter()
        .rfind(|e| e.text.as_deref() == Some("6."))
        .ok_or("no 6.")?;
    assert_eq!(said.role, "text", "6. is drawn as words");
    assert!(
        shown.iter().all(|e| e.role != "list"),
        "no list in the reply"
    );
    Ok(())
}

/// Dies with "turn 0 · 0 · $0.00": a context the server has not counted is no number, and a
/// bare 0 between the turn and the cost names nothing.
#[test]
fn a_session_with_no_context_counted_says_no_bare_zero() {
    let thread = yd_core::reduce::threads::Thread::new(yd_core::ids::ThreadId::new("t"));
    assert_eq!(super::meta(&thread), "turn 0 · $0.00");
}

/// Dies with the sent words back in the box: on a phone the field gives up the keyboard as the
/// finger lands on Send, and the box was filled again from the pane's kept copy of the draft.
#[test]
fn send_pressed_after_the_field_lost_focus_empties_the_box() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::answered_beside, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Text("and five?".into()), false);
    // A press on the conversation takes the keyboard from the field.
    let [x, y, _, _] = rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.conversation"))
        .ok_or("no conversation")?
        .rect;
    rt.pointer_down(x + 4.0, y + 4.0);
    rt.pointer_up(x + 4.0, y + 4.0);
    rt.frame(0.016);
    press(&mut rt, "chat-0.composer.send")?;
    let tree = rt.elements();
    let field = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.composer.input"));
    let words = field.and_then(|e| e.text.as_deref());
    assert_eq!(words, Some(""), "the box is empty after the send");
    Ok(())
}

/// A new app on the server of `resume.jsonl`, whose ask was asked before it started.
fn restarted(hub: &mut Hub) {
    let lines: Vec<&str> = include_str!("../../../../../fixtures/wire/resume.jsonl")
        .lines()
        .collect();
    let replayed = lines
        .get(28)
        .into_iter()
        .chain(lines.get(29..34).unwrap_or_default());
    let _ = yd_core::wire::replay::play(
        &mut hub.model,
        &replayed.copied().collect::<Vec<_>>().join("\n"),
    );
}

#[test]
fn a_lost_approval_says_yi_still_waits_and_a_prompt_says_why_it_is_not_sent()
-> Result<(), Box<dyn Error>> {
    let mut rt = draw(restarted, (270.0, 750.0))?;
    let tree = rt.elements();
    let lost = tree.iter().find(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.starts_with("This approval was lost when the app quit"))
    });
    let lost = lost.ok_or_else(|| format!("no lost line in {}", texts(&tree)))?;
    assert!(
        lost.rect[3] > 14.0,
        "the reason wraps, it is not cut: {:?}",
        lost.rect
    );
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Text("Please continue.".into()), false);
    key(&mut rt, Key::Enter, false);
    let tree = rt.elements();
    assert!(
        has(
            &tree,
            "not sent, a lost approval holds the run · Please continue."
        ),
        "a prompt to a held run reads as queued: {}",
        texts(&tree)
    );
    Ok(())
}

/// The keycap drawn inside the button keyed `key`, if any.
fn cap_in(tree: &[ElementInfo], key: &str) -> Option<String> {
    let at = tree.iter().position(|e| e.key.as_deref() == Some(key))?;
    let under = |e: &&ElementInfo| {
        std::iter::successors(e.parent, |p| tree.get(*p).and_then(|e| e.parent)).any(|p| p == at)
    };
    let caps = tree
        .iter()
        .filter(under)
        .filter(|e| e.role == yd_ui::kit::key_hint::KEYCAP);
    let cap = caps.into_iter().next()?;
    let index = tree.iter().position(|e| std::ptr::eq(e, cap))?;
    let text = tree
        .iter()
        .find(|e| e.parent == Some(index) && e.text.is_some());
    text.and_then(|e| e.text.clone())
}

#[test]
fn cmd_return_allows_yis_narrowest_scope_and_never_the_whole_tree() -> Result<(), Box<dyn Error>> {
    for (setup, want) in [
        (scenes::dogfood as fn(&mut Hub), "allow_always"),
        (scenes::at_root, "allow_always"),
    ] {
        let mut rt = draw(setup, (336.0, 750.0))?;
        let tree = rt.elements();
        let marked = "chat-0.asks.row.perm-e1.approval.always";
        assert_eq!(cap_in(&tree, marked).as_deref(), Some("⌘↵"), "{want}");
        let other = format!("chat-0.asks.row.perm-e1.option.{}", "allow_always_1");
        assert!(
            by(&tree, &other).is_ok() && cap_in(&tree, &other).is_none(),
            "{other}"
        );
        focus_card(&mut rt, "perm-e1")?;
        key(&mut rt, Key::Enter, true);
        assert_eq!(answers(&rt)?, [Some(want.to_owned())]);
    }
    Ok(())
}

#[test]
fn the_widest_always_button_wraps_inside_a_narrow_card() -> Result<(), Box<dyn Error>> {
    for width in [160.0, 270.0] {
        let rt = draw(scenes::at_root, (width, 750.0))?;
        let tree = rt.elements();
        let words = "Always allow edits anywhere in this tree";
        let label = tree
            .iter()
            .find(|e| !e.exiting && e.text.as_deref() == Some(words));
        let [x, _, w, _] = label.ok_or("the widest answer is not drawn")?.rect;
        assert!(x + w <= width + 0.5, "cut at {width}: {x} + {w}");
    }
    Ok(())
}

/// Dies with a wait drawn as a bare step that names no command, a job's own arrival as a note
/// of markup, and the Background section saying nothing runs while a job does.
#[test]
fn a_job_is_named_at_every_call_about_it_and_listed_while_it_runs() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::waits, (1400.0, 900.0))?;
    let tree = rt.elements();
    for needle in [
        "job 26 · in the background",
        "1:00 became a job · limit 10:00",
        "job 26 · exit 1",
        "0:39 exit 1 while a wait of 4:00 was open",
        "job 25 · exit 0 · on its own",
        "1:39 exit 0 with no wait open · limit 10:00",
        "met · 9:20 · 56 probes",
        "… 3 earlier changes",
        "2:30 pending  gate (test)",
        "9:20 met no row says pending",
        "job 27 · 0:12 of 4:00",
        "Job 27 cargo nextest run --workspace",
    ] {
        assert!(has(&tree, needle), "lacks {needle:?}: {}", texts(&tree));
    }
    for needle in [
        "async_result",
        "<watcher",
        "still running after",
        "Nothing running in the background",
        "Job 26",
    ] {
        assert!(!has(&tree, needle), "shows {needle:?}: {}", texts(&tree));
    }
    Ok(())
}

/// The recording is a real turn `yi serve` played from a script: three todos, each bash call
/// naming its own, the first closed by the call after it and the next two by their own.
#[test]
fn a_finished_plan_step_folds_to_one_line_and_opens_on_a_press() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::planned, (560.0, 900.0))?;
    let tree = rt.elements();
    let first = inside(&tree, "chat-0.plan.1.t1")?;
    assert!(
        first.contains("1 of 3 · Write the note · 1 step") && first.contains("wrote note.txt"),
        "the fold names the step, its calls and the line it was closed on: {first:?}"
    );
    let second = inside(&tree, "chat-0.plan.1.t2")?;
    assert!(
        second.contains("2 of 4 · Commit the note · 2 steps"),
        "both of the second step's calls are counted under it: {second:?}"
    );
    assert!(
        !has(&tree, "echo wrote note.txt"),
        "folded, a finished step hides its rows"
    );
    assert!(
        !tree
            .iter()
            .any(|e| e.key.as_deref() == Some("chat-0.plan.1.t4")),
        "a step with no call draws no line of its own"
    );
    press(&mut rt, "chat-0.plan.1.t1")?;
    assert!(
        has(&rt.elements(), "echo wrote note.txt"),
        "a press opens the step's rows"
    );
    assert!(
        !has(&rt.elements(), "git status --short"),
        "and only that step's"
    );
    Ok(())
}

#[test]
fn the_step_in_hand_stays_open_over_its_rows() -> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::planning, (560.0, 900.0))?;
    let tree = rt.elements();
    let head = inside(&tree, "chat-0.plan.1.t2")?;
    assert!(
        head.contains("2 of 4") && head.contains("Commit the note"),
        "the step in hand is named: {head:?}"
    );
    assert!(
        !head.contains("step"),
        "it is not a fold, so it counts nothing yet: {head:?}"
    );
    assert!(has(&tree, "git add note.txt"), "its call is drawn under it");
    let place = |key: &str| {
        let hit = tree.iter().find(|e| e.key.as_deref() == Some(key));
        hit.map(|e| e.rect[1]).ok_or(format!("no {key}"))
    };
    assert!(
        place("chat-0.plan.1.t1")? < place("chat-0.plan.1.t2")?
            && place("chat-0.plan.1.t2")? < place("chat-0.step.p3")?,
        "the finished step, then the one in hand, then its call"
    );
    Ok(())
}

#[test]
fn the_plan_panel_above_the_composer_says_the_step_in_hand_and_goes_with_the_list()
-> Result<(), Box<dyn Error>> {
    let rt = draw(scenes::planning, (560.0, 900.0))?;
    let panel = inside(&rt.elements(), "chat-0.plan-panel")?;
    assert!(
        panel.starts_with("Plan 1 of 4 done") && panel.contains("Commit the note"),
        "it counts the list and names the step in hand: {panel:?}"
    );
    assert!(
        panel.contains("next  Report what landed"),
        "and what is next, which fits whole here: {panel:?}"
    );
    let wide = draw(scenes::planning, (1100.0, 900.0))?;
    let side: Vec<String> = (0..4)
        .filter_map(|at| {
            let key = format!("chat-0.environment.todo.{at}");
            inside(&wide.elements(), &key).ok()
        })
        .collect();
    assert_eq!(
        side.first().zip(side.get(1)),
        Some((
            &"✓ Write the note".to_owned(),
            &"▶ Commit the note".to_owned()
        )),
        "the side column lists the items with their marks: {side:?}"
    );
    assert_eq!(side.len(), 4, "every item of the list is there: {side:?}");
    let count = inside(&wide.elements(), "chat-0.environment.plan")?;
    assert_eq!(
        count, "Plan 1 of 4 done",
        "the side column counts as the panel does"
    );
    let none = draw(scenes::mockup, (560.0, 900.0))?;
    assert!(
        inside(&none.elements(), "chat-0.plan-panel").is_err(),
        "a thread with no list has no panel"
    );
    Ok(())
}

/// An earlier turn is kept between frames; opening its thought must still draw the whole.
#[test]
fn a_thought_in_an_earlier_turn_opens_on_a_press() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::thought_earlier, (480.0, 1400.0))?;
    let face = "chat-0.message.1.thought.0";
    let end = "Write the answer now, mark todos done.";
    assert!(
        has(&rt.elements(), "Did you finish?"),
        "the second turn is drawn"
    );
    assert!(!has(&rt.elements(), end), "folded, the thought is one line");
    press(&mut rt, face)?;
    assert!(
        has(&rt.elements(), end),
        "a press opens the earlier turn's thought"
    );
    press(&mut rt, face)?;
    assert!(!has(&rt.elements(), end), "a second press folds it");
    Ok(())
}

/// Dies with reasoning that is a folded line from its first word: the newest of it must be read
/// as it comes, in a window that never pushes the chat away, then fold to one line with its time.
#[test]
fn a_thought_is_read_as_it_is_reasoned_and_folds_once_the_answer_starts()
-> Result<(), Box<dyn Error>> {
    let live = "chat-0.message.0.thought.0.live";
    let end = "Write the answer now, mark todos done.";
    for width in [390.0, 480.0] {
        let rt = draw(scenes::thinking, (width, 900.0))?;
        let all = rt.elements();
        assert!(has(&all, "Thinking · 12 s · 2.9K chars"), "its measure");
        let read = inside(&all, live)?;
        assert!(read.contains(end), "its newest words: {read:?}");
        let at = |key: &str| {
            let of = all.iter().find(|e| e.key.as_deref() == Some(key));
            of.map(|e| e.rect).ok_or_else(|| format!("no {key}"))
        };
        let (words, window) = (at(live)?, at("chat-0.message.0.thought.0.window")?);
        assert!(window[3] < 200.0, "a window, not the whole: {window:?}");
        let (last, bottom) = (words[1] + words[3], window[1] + window[3]);
        assert!((last - bottom).abs() < 1.0, "it ends on the newest line");
    }
    let rt = draw(scenes::thinking_over, (480.0, 900.0))?;
    let all = rt.elements();
    assert!(
        has(&all, "Thought · 12 s · 2.9K chars"),
        "folded, with its time"
    );
    assert!(!has(&all, end), "folded");
    assert!(has(&all, "There are 53."), "the answer is under it");
    Ok(())
}

#[test]
fn a_press_opens_a_long_thought_whole_in_place_and_a_second_folds_it() -> Result<(), Box<dyn Error>>
{
    let mut rt = draw(scenes::thought, (480.0, 900.0))?;
    let face = "chat-0.message.0.thought.0";
    let end = "Write the answer now, mark todos done.";
    assert!(!has(&rt.elements(), end), "folded, the thought is one line");
    press(&mut rt, face)?;
    let whole = inside(&rt.elements(), &format!("{face}.whole"))?;
    assert!(
        whole.starts_with("The unwraps: 53 in runtime/src") && whole.ends_with(end),
        "a press shows all of it: {whole:?}"
    );
    press(&mut rt, face)?;
    assert!(!has(&rt.elements(), end), "a second press folds it");
    Ok(())
}

/// The rows built over `frames` frames that each move the clock, by call id.
fn rebuilt(rt: &mut Runtime<Win>, frames: u64) -> Vec<String> {
    use crate::chat::tools::BUILT;
    BUILT.with_borrow_mut(Vec::clear);
    for _ in 0..frames {
        rt.update(|win: &mut Win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                hub.model.now = yd_core::ids::Millis(hub.model.now.0.saturating_add(1_000));
            }
        });
        rt.frame(0.016);
    }
    BUILT.with_borrow_mut(std::mem::take)
}

/// Dies when a finished row is built again each frame, or a row still moving is kept.
#[test]
fn a_finished_tool_row_is_built_once_and_a_live_one_every_frame() -> Result<(), Box<dyn Error>> {
    crate::chat::tools::BUILT.with_borrow_mut(Vec::clear);
    let mut rt = draw(scenes::tools, (1400.0, 900.0))?;
    let mut built = crate::chat::tools::BUILT.with_borrow(Vec::clone);
    built.extend(rebuilt(&mut rt, 5));
    built.sort();
    let once: Vec<String> = (1..=8).map(|n| format!("t{n}")).collect();
    assert_eq!(built, once, "each finished row once");
    let mut rt = draw(scenes::dogfood, (1400.0, 900.0))?;
    let built = rebuilt(&mut rt, 5);
    let asking = built.iter().filter(|id| *id == "e1").count();
    assert_eq!(asking, 5, "the step its ask holds, every frame: {built:?}");
    Ok(())
}

/// Dies when a running wait's row is kept and its clock stops.
#[test]
fn a_running_waits_clock_still_moves() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::waits, (1400.0, 900.0))?;
    assert!(has(&rt.elements(), "job 27 · 0:12 of 4:00"));
    rebuilt(&mut rt, 5);
    let tree = rt.elements();
    assert!(has(&tree, "job 27 · 0:17 of 4:00"), "{}", texts(&tree));
    Ok(())
}

/// Dies when a kept finished row misses that the reader opened or closed it.
#[test]
fn a_press_on_a_finished_row_opens_and_closes_it() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::tools, (1400.0, 900.0))?;
    let opened = |rt: &Runtime<Win>| {
        let tree = rt.elements();
        let key = Some("chat-0.step.t3.detail");
        tree.iter().any(|e| !e.exiting && e.key.as_deref() == key)
    };
    assert!(!opened(&rt), "t3 starts closed");
    press(&mut rt, "chat-0.step.t3")?;
    assert!(opened(&rt), "a press opens it");
    press(&mut rt, "chat-0.step.t3")?;
    assert!(!opened(&rt), "a second press closes it");
    Ok(())
}

/// `crates/runtime/tests/fixtures/documents/checker.png`, the 64x64 PNG Yi's read tests open.
const CHECKER: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAABQklEQVR42u3XkbeDcBwF8EEQBMEgCIJBEAwGQRAMgsEgCAZBMAgGg8EgCILBYBAEgyAIgiAIgkEQBIPBIAiCIBgEnfPe+wd+NHz3y/d8z/nQPXf2QzhBEBaLhSiKkiQtl8vVaiXLsqIopLxpmpZl7fd727YPh8PxeDydTufzmZS/3+9hGEZRFMdxkiRpmmZZluc5Kd80Tdu2Xdf1fT8Mw+fzGcdxmqYZAAAAAAAAXwH+jqIomqYZhmFZdj6fcxzH8zzpkaqq6/Va07TNZrPdbnVdNwxjt9uR8o7juK7red7lcrler7fbzff9IAhI+aIoHo9HWZZVVdV1/Xw+X6/X+/0m5QEAAAAAAPgOgCYGAAAAAMAeQBMDAAAAAGAPoIkBAAAAALAH0MQAAAAAANgDaGIAAAAAAOwBNDEAAAAAwL8B/AL2QboOsbxd2QAAAABJRU5ErkJggg==";

/// The recorded tools turn, its read of `src/lib.rs` (the text ending `67:}`) carrying that
/// PNG beside its text, the block a read of a picture returns, in every frame that holds it.
fn pictured(hub: &mut Hub) {
    let image =
        format!(r#"67:}}"}},{{"type":"image","data":"{CHECKER}","mimeType":"image/png"}}]"#);
    for line in scenes::TOOLS.lines() {
        let _ =
            yd_core::wire::replay::play_line(&mut hub.model, &line.replace(r#"67:}"}]"#, &image));
    }
}

/// Dies with a tool's picture Desktop drops: a read's 64x64 PNG draws under its step at its own
/// size with a press that opens it; a kernel cell's chart stays in its notebook.
#[test]
fn a_tool_results_picture_draws_under_its_step() -> Result<(), Box<dyn Error>> {
    let rt = draw(pictured, (336.0, 750.0))?;
    let tree = rt.elements();
    let drawn = |e: &&ElementInfo| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.contains(".step.t2.picture.")
    };
    let picture = tree
        .iter()
        .find(drawn)
        .ok_or("no picture under the read's step")?;
    let [_, _, w, h] = picture.rect;
    assert!(
        (w - 64.0).abs() < 0.5 && (h - 64.0).abs() < 0.5,
        "drawn {w}x{h}"
    );
    assert_eq!(
        picture.label.as_deref(),
        Some("Open the picture in the web pane")
    );
    let others = tree.iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        !e.exiting && key.contains(".picture.") && !key.contains(".step.t2.")
    });
    assert_eq!(
        others.count(),
        0,
        "a step whose result has no picture drew one"
    );

    let kernel = draw(
        |hub| {
            let turn = include_str!("../../../../../fixtures/wire/kernel-cells.jsonl");
            let _ = yd_core::wire::replay::play(&mut hub.model, turn);
        },
        (336.0, 750.0),
    )?;
    let tree = kernel.elements();
    let key = |e: &ElementInfo| e.key.clone().unwrap_or_default();
    assert!(
        tree.iter().any(|e| key(e).ends_with(".step.k4")),
        "no step for the chart's cell"
    );
    assert!(
        !tree.iter().any(|e| key(e).contains(".picture.")),
        "the kernel's chart drew in the chat as well as its notebook"
    );
    Ok(())
}

/// A thread of six turns, each a prompt and its answer.
fn six_turns(hub: &mut Hub) {
    scenes::long(hub, 6);
}

fn bubbles(rt: &Runtime<Win>) -> usize {
    let shown = rt.elements();
    let rows = shown.iter().filter(|e| !e.exiting);
    rows.filter(|e| e.key.as_deref().is_some_and(|k| k.contains(".message.")))
        .count()
}

/// Past the pane's byte budget it draws the tail and a row naming what it let go, the cap and
/// the one press that draws the rest; under it, nothing is said.
#[test]
fn a_thread_past_the_panes_byte_budget_draws_its_tail_and_offers_the_rest()
-> Result<(), Box<dyn Error>> {
    let mut rt = draw(six_turns, (600.0, 750.0))?;
    let whole = bubbles(&rt);
    assert!(whole > 2, "the scene has one turn only: {whole}");
    let tree = rt.elements();
    assert!(has(&tree, "Question 0"), "the oldest turn is missing");
    assert!(
        !has(&tree, "MAX_BYTES"),
        "a thread under the budget said something"
    );
    rt.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut()
            && let Some(chat) = hub.panes.get_mut::<super::Chat>(Some(SCENE_PANE))
        {
            chat.budget = crate::chat::messages::Budget(1);
        }
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let tree = rt.elements();
    let tail = bubbles(&rt);
    assert!(tail < whole, "the budget cut nothing: {tail} of {whole}");
    assert!(!has(&tree, "Question 0"), "the oldest turn is drawn");
    assert!(has(&tree, "Question 5"), "the newest turn is missing");
    assert!(
        has(&tree, "MAX_BYTES, 2 MiB"),
        "no row naming the cap: {}",
        texts(&tree)
    );
    assert!(
        has(&tree, "messages drawn (MAX_BYTES"),
        "no kept of total: {}",
        texts(&tree)
    );
    assert!(
        has(&tree, "press to draw them all"),
        "no one action: {}",
        texts(&tree)
    );
    let row = tree
        .iter()
        .find(|e| e.key.as_deref() == Some("chat-0.budget"))
        .ok_or("no budget row")?;
    let [x, y, w, h] = row.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.pointer_up(x + 4.0, y + 4.0);
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let tree = rt.elements();
    assert_eq!(bubbles(&rt), whole, "the press drew every turn");
    assert!(
        has(&tree, "lifted here"),
        "no row saying the budget is lifted: {}",
        texts(&tree)
    );
    Ok(())
}

/// [`scenes::thought`] in a finger's theme.
fn phone_thought(hub: &mut Hub) {
    scenes::thought_earlier(hub);
    hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
}

/// A finger's tap at the middle of `key`'s drawn rect.
fn tap_at(rt: &mut Runtime<Win>, key: &str, at: f64) -> Result<(), Box<dyn Error>> {
    let tree = rt.elements();
    let hit = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    let [x, y, w, h] = hit.ok_or_else(|| format!("no {key}"))?.rect;
    rt.touch(1, rune::TouchPhase::Started, x + w / 2.0, y + h / 2.0, at);
    rt.touch(
        1,
        rune::TouchPhase::Ended,
        x + w / 2.0,
        y + h / 2.0,
        at + 0.05,
    );
    // The page glides to what a tap opened, and a finger on a gliding page only stops it.
    for _ in 0..40 {
        rt.frame(0.016);
    }
    Ok(())
}

/// Dies with an opened thought a finger cannot close on a phone: its header was a strip one glyph
/// tall above the whole thought, and a tap on the thought itself did nothing.
#[test]
fn a_phones_open_thought_closes_on_a_tap_on_it_or_its_header() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(phone_thought, (390.0, 320.0))?;
    let face = "chat-0.message.1.thought.0";
    let whole = format!("{face}.whole");
    tap_at(&mut rt, face, 0.0)?;
    let tall = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(face));
    let tall = tall.map_or(0.0, |e| e.rect[3]);
    let finger = yd_ui::theme::scale::line_hit(&rt.state.hub.try_borrow()?.model.tokens);
    assert!(
        tall + 0.5 >= finger,
        "the header is a finger's height: {tall} of {finger}"
    );
    tap_at(&mut rt, &whole, 1.0)?;
    assert!(
        !has(&rt.elements(), "Write the answer now, mark todos done."),
        "a tap on it closes it"
    );
    tap_at(&mut rt, face, 2.0)?;
    tap_at(&mut rt, face, 3.0)?;
    assert!(
        !has(&rt.elements(), "Write the answer now, mark todos done."),
        "the header closes it too"
    );
    Ok(())
}

/// `yi serve` 0.1556.0 on faux/faux-1 whose turn is one `answer` call: `tools/fixtures/chat_edits.py
/// WORK answer` recorded it.
const ANSWER: &str = include_str!("../../../../../fixtures/wire/answer-call.jsonl");
/// The recording's row with the first words of the reply, written in the call.
const WRITTEN: usize = 21;

/// The labels of the replies drawn.
fn replies(rt: &Runtime<Win>) -> Vec<String> {
    let drawn = rt.elements().into_iter().filter(|e| !e.exiting);
    let answers = drawn.filter(|e| e.key.as_deref().is_some_and(|key| key.ends_with(".answer")));
    answers.filter_map(|e| e.label).collect()
}

/// Dies with a reply that appears whole, once its call has ended: its words are drawn as the call
/// is written, one copy of them from the first to the stored reply, never fewer than before.
#[test]
fn the_final_reply_is_drawn_as_its_call_is_written() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::empty, (390.0, 700.0))?;
    let mut last = String::new();
    for (at, line) in ANSWER.lines().enumerate() {
        {
            let mut hub = rt.state.hub.try_borrow_mut()?;
            yd_core::wire::replay::play_line(&mut hub.model, line)?;
            let made = hub.model.wire.threads.keys().next().cloned();
            if let Some(id) = made {
                yd_ui::shown::pick(&mut hub, WindowId(0), id);
            }
        }
        rt.update(|_, _| {});
        rt.frame(0.016);
        let shown = replies(&rt);
        if at < WRITTEN {
            assert!(shown.is_empty(), "row {at}: {shown:?}");
            continue;
        }
        let [now] = shown.as_slice() else {
            return Err(format!("row {at} draws {} replies: {shown:?}", shown.len()).into());
        };
        assert!(now.starts_with(&last), "row {at}: {last:?} became {now:?}");
        last.clone_from(now);
        if at == WRITTEN {
            assert_eq!(last, "Done: the retry gate is in.\n\nThe retry gat");
        }
    }
    let stored = "Done: the retry gate is in.\n\nThe retry gate waits **two** seconds, then asks again.\n\n- It gives up after five tries.\n- Café ☕ is kept whole.";
    assert_eq!(last, stored);
    Ok(())
}

/// Dies with a reply the host refused left standing: the call's result says it is held.
#[test]
fn a_refused_reply_is_taken_back() -> Result<(), Box<dyn Error>> {
    let held = ANSWER.replace(r#""outcome": "accepted""#, r#""outcome": "held""#);
    assert_ne!(held, ANSWER);
    let mut rt = draw(scenes::empty, (390.0, 700.0))?;
    let mut drawn = Vec::new();
    for line in held.lines().take(39) {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        yd_core::wire::replay::play_line(&mut hub.model, line)?;
        let made = hub.model.wire.threads.keys().next().cloned();
        if let Some(id) = made {
            yd_ui::shown::pick(&mut hub, WindowId(0), id);
        }
        drop(hub);
        rt.update(|_, _| {});
        rt.frame(0.016);
        drawn.push(replies(&rt).len());
    }
    assert!(drawn.contains(&1), "it was drawn as it came: {drawn:?}");
    assert_eq!(drawn.last(), Some(&0), "{drawn:?}");
    Ok(())
}

/// Dies with "Your IPython kernel state was revived …" and its names over half a phone's screen:
/// a long note is one line, which a press opens and closes again.
#[test]
fn a_long_note_is_one_line_until_it_is_pressed() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(scenes::revived, (390.0, 700.0))?;
    let fold = |rt: &Runtime<Win>| {
        let tree = rt.elements();
        let named = |e: &&ElementInfo| e.key.as_deref().is_some_and(|k| k.ends_with(".folds"));
        tree.iter().find(named).map(|e| e.rect).ok_or("no note")
    };
    let [x, y, _, shut] = fold(&rt)?;
    assert!(shut <= 28.0, "folded it is {shut} tall");
    rt.pointer_down(x + 40.0, y + 8.0);
    rt.pointer_up(x + 40.0, y + 8.0);
    for _ in 0..60 {
        rt.frame(0.016);
    }
    let [_, _, _, open] = fold(&rt)?;
    assert!(open > 60.0, "opened it is {open} tall");
    assert!(has(&rt.elements(), "These names are available again"));
    Ok(())
}
