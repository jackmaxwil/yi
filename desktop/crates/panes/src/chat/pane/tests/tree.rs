//! The session tree: Esc twice in the empty box or `/tree` opens it over a real rewound thread.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::reduce::threads::tree::Filter;
use yd_ui::pane::SCENE_PANE;
use yd_ui::win::Win;

use super::super::{Chat, scenes, tree};
use super::{draw, inside, key, press, settle};

const TREE: &str = "chat-0.tree";

fn open(rt: &Runtime<Win>) -> Result<Option<tree::Open>, Box<dyn Error>> {
    let hub = rt.state.hub.try_borrow()?;
    let chat = hub
        .panes
        .get::<Chat>(Some(SCENE_PANE))
        .ok_or("no chat state")?;
    Ok(chat.tree.clone())
}

/// The words inside `key`, one space between each.
pub(super) fn words(rt: &Runtime<Win>, key: &str) -> Result<String, Box<dyn Error>> {
    let found = inside(&rt.elements(), key)?;
    Ok(found.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn focused(rt: &Runtime<Win>) -> Option<String> {
    let tree = rt.elements();
    tree.into_iter()
        .find(|e| e.focused && !e.exiting)
        .and_then(|e| e.key)
}

fn shows(rt: &Runtime<Win>) -> bool {
    let tree = rt.elements();
    tree.iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(TREE))
}

#[test]
fn esc_twice_in_the_empty_box_opens_the_tree_and_esc_closes_it() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "one Esc opens nothing");
    key(&mut rt, Key::Escape, false);
    assert!(shows(&rt), "the second does");
    assert_eq!(
        focused(&rt).as_deref(),
        Some(TREE),
        "the keys go to the tree"
    );
    let rows = words(&rt, TREE)?;
    for said in ["user: first question", "second question", "another way"] {
        assert!(rows.contains(said), "{said:?} in {rows:?}");
    }
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "Esc closes it");
    Ok(())
}

#[test]
fn words_in_the_box_or_a_running_turn_keep_esc_esc_from_the_tree() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    press(&mut rt, "chat-0.composer.input")?;
    key(&mut rt, Key::Text("a draft".into()), false);
    key(&mut rt, Key::Escape, false);
    key(&mut rt, Key::Escape, false);
    assert!(!shows(&rt), "a draft keeps the tree shut");
    let mut running = draw(scenes::mockup, (336.0, 750.0))?;
    press(&mut running, "chat-0.composer.input")?;
    key(&mut running, Key::Escape, false);
    key(&mut running, Key::Escape, false);
    assert!(
        !shows(&running),
        "Esc Esc in a running turn stops it, and opens nothing"
    );
    Ok(())
}

#[test]
fn the_tree_moves_filters_and_searches_as_the_terminal_does() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::scene, (336.0, 750.0))?;
    rt.update(|_, tx| tx.focus(TREE, false));
    rt.frame(0.016);
    key(&mut rt, Key::Up, false);
    let picked = open(&rt)?.and_then(|open| open.picked);
    let rows = words(&rt, &format!("{TREE}.row.{}", picked.ok_or("none picked")?))?;
    assert_eq!(
        rows, "└─ ● user: another way",
        "Up picks the row above the leaf's newest"
    );
    key(&mut rt, Key::Tab, false);
    assert_eq!(open(&rt)?.map(|open| open.filter), Some(Filter::User));
    key(&mut rt, Key::Text("second".into()), false);
    let shown = words(&rt, TREE)?;
    assert!(shown.contains("Search: second"), "{shown:?}");
    assert!(
        shown.contains("user: second question") && !shown.contains("another way"),
        "{shown:?}"
    );
    assert!(
        shown.contains("[user]"),
        "the filter says itself: {shown:?}"
    );
    Ok(())
}

/// Dies with the prompt a rewind left out lost: the box it is to be written again in stayed
/// empty. A draft in the box stays, and the prompt does not turn up once that is sent.
#[test]
fn the_prompt_a_rewind_left_out_is_put_back_in_an_empty_box_alone() -> Result<(), Box<dyn Error>> {
    const BOX: &str = "chat-0.composer.input";
    for draft in ["", "ein Entwurf"] {
        let mut rt = draw(tree::rewound, (336.0, 750.0))?;
        press(&mut rt, BOX)?;
        key(&mut rt, Key::Text(draft.into()), false);
        rt.update(|win: &mut Win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                for thread in hub.model.wire.threads.values_mut() {
                    thread.unsent = Some("second question".to_owned());
                }
            }
        });
        settle(&mut rt, 3, 0.016);
        if draft.is_empty() {
            assert_eq!(words(&rt, BOX)?, "second question");
            continue;
        }
        assert_eq!(words(&rt, BOX)?, draft);
        key(&mut rt, Key::Enter, false);
        settle(&mut rt, 3, 0.016);
        assert_eq!(words(&rt, BOX)?, "", "sent, and nothing comes after it");
    }
    Ok(())
}

#[test]
fn a_typed_tree_command_opens_the_tree_and_hands_it_the_keys() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    typed(&mut rt, "/tree")?;
    assert!(
        shows(&rt),
        "/tree opens the tree, not Yi's unknown-command note"
    );
    key(&mut rt, Key::Text("way".into()), false);
    let shown = words(&rt, TREE)?;
    assert!(
        shown.contains("Search: way"),
        "what is typed next searches: {shown:?}"
    );
    Ok(())
}

/// A real plan's two turns, every row shown: more than the panel draws at once.
fn life_all(hub: &mut yd_ui::win::Hub) {
    let _ = yd_core::wire::replay::play(&mut hub.model, scenes::LIFE);
    if let Some(chat) = hub.panes.get_mut::<Chat>(Some(SCENE_PANE)) {
        chat.tree = Some(tree::Open {
            filter: Filter::All,
            ..tree::Open::default()
        });
    }
}

#[test]
fn a_tree_longer_than_the_panel_names_the_rows_it_shows_and_how_to_reach_the_rest()
-> Result<(), Box<dyn Error>> {
    let rt = draw(life_all, (336.0, 750.0))?;
    let total = {
        let hub = rt.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let rows = thread.entries.rows();
        yd_core::reduce::threads::tree::shown(&rows, Filter::All, "").len()
    };
    assert!(total > 12, "the recording lists {total} rows");
    let drawn = rt.elements();
    let rows = drawn.iter().filter(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chat-0.tree.row."))
    });
    assert_eq!(rows.count(), 12, "the panel draws twelve rows");
    let cut = words(&rt, "chat-0.tree.cut")?;
    let from = total - 11;
    assert_eq!(
        cut,
        format!("[…] rows {from}–{total} of {total} · ↑↓ PgUp PgDn reach the rest")
    );
    Ok(())
}

/// The planned recording up to its `_yi/plan` call: the thread resumed, its ledger not read.
const PLANNED: &str = include_str!("../../../../../../fixtures/wire/plan-tree.jsonl");

fn before_the_read(hub: &mut yd_ui::win::Hub) {
    let lines: Vec<&str> = PLANNED.lines().take(7).collect();
    let _ = yd_core::wire::replay::play(&mut hub.model, &lines.join("\n"));
}

pub(super) type Sent = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

pub(super) fn sent(rt: &Runtime<Win>) -> Result<Sent, Box<dyn Error>> {
    let sent = Sent::default();
    let log = std::rc::Rc::clone(&sent);
    rt.state.hub.try_borrow_mut()?.set_sink(move |effect| {
        if let yd_core::msg::Effect::Wire(request) = effect {
            log.borrow_mut().push(request.line);
        }
    });
    Ok(sent)
}

/// The server's answer to the request `asked`, from `row`, the recording's own answer to its
/// line 7.
fn answer(rt: &mut Runtime<Win>, asked: &str, row: &str) -> Result<(), Box<dyn Error>> {
    let id = asked
        .split("\"id\":")
        .nth(1)
        .and_then(|rest| rest.split(',').next());
    let frame = row.strip_prefix(r#"{"dir":"recv","frame":"#);
    let frame = frame
        .and_then(|frame| frame.strip_suffix('}'))
        .ok_or("not a recv row")?;
    let recorded = frame
        .split("\"id\":")
        .nth(1)
        .and_then(|rest| rest.split(',').next());
    let (Some(id), Some(recorded)) = (id, recorded) else {
        return Err("no request id".into());
    };
    let frame = frame.replacen(&format!("\"id\":{recorded},"), &format!("\"id\":{id},"), 1);
    rt.update(|win: &mut Win, _| {
        let event = yd_core::wire::event::WireEvent::Line(frame.clone());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(event));
    });
    for _ in 0..30 {
        rt.frame(0.016);
    }
    Ok(())
}

fn recorded(line: usize) -> Result<&'static str, Box<dyn Error>> {
    Ok(PLANNED.lines().nth(line).ok_or("no such line")?)
}

fn typed(rt: &mut Runtime<Win>, line: &str) -> Result<(), Box<dyn Error>> {
    press(rt, "chat-0.composer.input")?;
    key(rt, Key::Text(line.into()), false);
    key(rt, Key::Enter, false);
    for _ in 0..3 {
        rt.frame(0.016);
    }
    Ok(())
}

#[test]
fn plantree_reads_the_ledger_and_draws_each_todo_with_its_edges() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(before_the_read, (720.0, 900.0))?;
    let lines = sent(&rt)?;
    typed(&mut rt, "/plantree")?;
    assert_eq!(
        focused(&rt).as_deref(),
        Some(TREE),
        "the keys go to the tree"
    );
    let asked = {
        let lines = lines.borrow();
        let found: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("\"_yi/plan\""))
            .collect();
        let [asked] = found.as_slice() else {
            return Err(format!("one plan read, not {lines:?}").into());
        };
        assert!(
            asked.contains("01a25458-632f-79a4-8a33-23aefd6b85ad"),
            "{asked}"
        );
        (*asked).clone()
    };
    assert_eq!(words(&rt, "chat-0.tree.none")?, "Reading the plan…");
    // The answer recorded on line 13 (counted from one) to the same request.
    answer(&mut rt, &asked, recorded(12)?)?;
    let title = words(&rt, "chat-0.tree.title")?;
    assert_eq!(
        title,
        "plan stop-notebook-and-reader-lag v2 touched 2: 1 ready, 0 running, 0 blocked, 0 done of 5"
    );
    let shown = words(&rt, TREE)?;
    for row in [
        "stop-notebook-and-reader-lag v2 · Stop notebook and reader lag · active",
        "├─ ☐ Add budget rows that measure the three lags, red today",
        "├─ ☐ Keep each notebook cell's input between redraws and cap it at 500 lines",
        "└─ after: Add budget rows that measure the three lags, red today",
        "└─ ☐ Land: full desktop gate, every budget, scene pictures, change file",
    ] {
        assert!(shown.contains(row), "{row:?} in {shown:?}");
    }
    let rows = rt.elements();
    let count = rows.iter().filter(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chat-0.tree.row."))
    });
    assert_eq!(
        count.count(),
        10,
        "the head, five todos and four after edges"
    );
    key(&mut rt, Key::Enter, false);
    assert!(
        !shows(&rt),
        "Return closes the plan tree, as in the terminal"
    );
    Ok(())
}

/// Dies with a dropped todo in the tree, or the branch still closed on it: the recorded plan
/// with its last todo dropped draws the four before it, the fourth closing the branch.
#[test]
fn plantree_draws_no_dropped_todo() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(before_the_read, (720.0, 900.0))?;
    let lines = sent(&rt)?;
    typed(&mut rt, "/plantree")?;
    let asked = lines
        .borrow()
        .iter()
        .find(|l| l.contains("\"_yi/plan\""))
        .cloned();
    let land = r#""label":"Land: full desktop gate, every budget, scene pictures, change file""#;
    let row = recorded(12)?.replace(
        &format!(r#"{land},"state":"pending""#),
        &format!(r#"{land},"state":"abandoned""#),
    );
    answer(&mut rt, &asked.ok_or("no plan read")?, &row)?;
    let shown = words(&rt, TREE)?;
    assert!(!shown.contains("Land: full desktop gate"), "{shown:?}");
    let last = "└─ ☐ Colour only files under 64 KiB on the UI thread";
    assert!(shown.contains(last), "{last:?} in {shown:?}");
    Ok(())
}

#[test]
fn plantree_on_a_thread_with_no_plan_says_the_servers_words() -> Result<(), Box<dyn Error>> {
    let mut rt = draw(before_the_read, (336.0, 750.0))?;
    let lines = sent(&rt)?;
    typed(&mut rt, "/plantree")?;
    let asked = lines
        .borrow()
        .iter()
        .find(|l| l.contains("\"_yi/plan\""))
        .cloned();
    // The refusal recorded on line 20 for the session that has no plan.
    answer(&mut rt, &asked.ok_or("no plan read")?, recorded(19)?)?;
    assert_eq!(
        words(&rt, "chat-0.tree.none")?,
        "no plan is open under $PROJECT/.yi/plans"
    );
    Ok(())
}

#[test]
fn editor_with_nowhere_to_write_the_draft_says_so_and_asks_yi_nothing() -> Result<(), Box<dyn Error>>
{
    let mut rt = draw(tree::rewound, (336.0, 750.0))?;
    let lines = sent(&rt)?;
    typed(&mut rt, "/editor")?;
    assert!(lines.borrow().is_empty(), "{:?}", lines.borrow());
    let said = rt
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect::<Vec<_>>();
    let note = "/editor could not open an editor here: edit the draft in the box";
    assert!(said.iter().any(|words| words.contains(note)), "{said:?}");
    Ok(())
}
