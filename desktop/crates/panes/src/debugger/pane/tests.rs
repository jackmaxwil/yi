//! What someone debugging would notice if the pane broke, drawn in process with no GPU.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime, Tx};
use yd_core::address::uri::Address;
use yd_core::command::table::Target;
use yd_core::command::tools::debug;
use yd_core::grid::{self, step::GridMsg};
use yd_core::ids::{CommandId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Effect;
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugFrame, DebugLaunch, DebugState, DebugStatus,
    stand_in,
};
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::threads::Thread;
use yd_core::row::{Tone, Value};
use yd_ui::grid_view::view::alone;
use yd_ui::menu::command_box;
use yd_ui::pane::{PaneDef, SCENE_PANE};
use yd_ui::shown;
use yd_ui::win::{Hub, Win};

use super::session::{Control, asks};
use super::{DEF, scenes, why};
use crate::debugger::{desc, fields, rows, source};
use crate::test_support::settle;

type Check = Result<(), Box<dyn Error>>;
type Window = Runtime<Win>;
type Sent = Rc<RefCell<Vec<Effect>>>;

static DEFS: [&PaneDef; 1] = [&DEF];
const PANE: &str = "debugger-0";

fn root(win: &Win, cx: &mut rune::Cx<Win>) -> rune::El {
    let Ok(hub) = win.hub.try_borrow() else {
        return rune::col();
    };
    alone(win, &hub, cx, PaneKind::Debugger)
}

/// As each app's window does: the pane carries its own commands out.
fn carried(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    super::carry(win, tx, command, target, |_, _, _| {})
}

fn scene(name: &str) -> Result<(Window, Sent), Box<dyn Error>> {
    sized(name, (900.0, 700.0))
}

fn sized(name: &str, size: (f32, f32)) -> Result<(Window, Sent), Box<dyn Error>> {
    let scene = scenes::SCENES
        .iter()
        .find(|scene| scene.name == name)
        .ok_or_else(|| format!("no scene {name}"))?;
    let hub = Hub::new(&DEFS, Vec::new());
    let sent = Sent::default();
    {
        let mut hub = hub.try_borrow_mut()?;
        command_box::install(&mut hub, &[], carried);
        hub.stage = scene.stage;
        (scene.setup)(&mut hub);
        let log = sent.clone();
        hub.set_sink(move |effect| log.borrow_mut().push(effect));
    }
    let mut rt = Runtime::new(Win::new(hub, WindowId(0)), root, size, Env::new(true, 1.0));
    settle(&mut rt, 12, 1.0 / 60.0);
    Ok((rt, sent))
}

fn find(rt: &Window, key: &str) -> Result<ElementInfo, String> {
    let live = rt.elements().into_iter().filter(|e| !e.exiting);
    live.into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .ok_or_else(|| format!("no element keyed {key}"))
}

/// The words in the keyed element, left to right, one space apart.
fn words(rt: &Window, key: &str) -> Result<String, String> {
    let [x, y, w, h] = find(rt, key)?.rect;
    let inside = |r: &[f32; 4]| {
        let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        cx >= x && cx <= x + w && cy >= y && cy <= y + h
    };
    let mut found: Vec<(f32, String)> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && inside(&e.rect))
        .filter_map(|e| Some((e.rect[0], e.text.filter(|t| !t.is_empty())?)))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let joined = found
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ");
    Ok(joined.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The words in the keyed element, top to bottom and then left to right.
fn stacked(rt: &Window, key: &str) -> Result<String, String> {
    let [x, y, w, h] = find(rt, key)?.rect;
    let inside = |r: &[f32; 4]| {
        let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        cx >= x && cx <= x + w && cy >= y && cy <= y + h
    };
    let mut found: Vec<([f32; 2], String)> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && inside(&e.rect))
        .filter_map(|e| {
            Some((
                [(e.rect[1] / 8.0).floor(), e.rect[0]],
                e.text.filter(|t| !t.is_empty())?,
            ))
        })
        .collect();
    found.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])));
    let joined = found
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ");
    Ok(joined.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn tap_at(rt: &mut Window, (x, y): (f32, f32)) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt, 12, 1.0 / 60.0);
}

fn tap(rt: &mut Window, key: &str) -> Check {
    let [x, y, w, h] = find(rt, key)?.rect;
    tap_at(rt, (x + w / 2.0, y + h / 2.0));
    Ok(())
}

fn press(rt: &mut Window, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

/// What a hand has asked the debugger since the scene drew. The pane itself asks how it stands.
fn asked(sent: &Sent) -> Vec<DebugAsk> {
    let mut asked = stand_in::asks(&sent.borrow());
    asked.retain(|ask| *ask != DebugAsk::Look);
    asked
}

/// Changes the scene's stop and tells the pane, as the server would after another app's press.
fn tell(rt: &mut Window, change: impl Fn(&mut DebugState)) {
    let mut now = scenes::stop();
    if let Some(state) = &mut now.state {
        state.rev += 1;
        change(state);
    }
    rt.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            stand_in::told(&mut hub.model, &scenes::thread(), &now);
        }
    });
    settle(rt, 12, 1.0 / 60.0);
}

/// How far down the pane the part keyed `end` is drawn.
fn down(rt: &Window, end: &str) -> Result<f32, Box<dyn std::error::Error>> {
    Ok(find(rt, &format!("{PANE}.{end}"))?.rect[1])
}

/// Types into the field `name` of the pane, and Return.
fn typed(rt: &mut Window, name: &str, text: &str) -> Check {
    tap(rt, &format!("{PANE}.{name}.input"))?;
    assert_eq!(
        rt.core().focused_editable_autocorrect(),
        Some(false),
        "it is code"
    );
    press(rt, Key::Text(text.into()));
    press(rt, Key::Enter);
    settle(rt, 12, 1.0 / 60.0);
    Ok(())
}

#[test]
fn the_paused_stop_shows_its_header_lists_and_console() -> Check {
    let (rt, _) = scene("debugger/mockup")?;
    assert_eq!(
        words(&rt, &format!("{PANE}.pane-header"))?,
        "LLDB api paused ▶ ↷ ↓ ↑ ⟲ ■"
    );
    assert_eq!(
        words(&rt, &format!("{PANE}.variables.row.var:self.refill_at"))?,
        "refill_at 1772.62s Instant"
    );
    assert_eq!(
        stacked(&rt, &format!("{PANE}.variables.detail.var:self.tokens"))?,
        "Watch Attach"
    );
    assert_eq!(
        words(&rt, &format!("{PANE}.stack.row.frame:3"))?,
        "#3 axum::serve no source"
    );
    assert_eq!(
        words(
            &rt,
            &format!("{PANE}.breakpoints.row.bp:src/routes/upload.rs:31")
        )?,
        "○ upload.rs:31 off"
    );
    assert_eq!(
        stacked(&rt, &format!("{PANE}.console"))?,
        "(lldb) breakpoint set -f rate_limit.rs -l 18 -c 'self.tokens == 0' Breakpoint 2: \
         where = api`Bucket::take + 96 at rate_limit.rs:18 (lldb) p self.refill_at - now \
         (core::time::Duration) 41.2s (lldb)"
    );
    Ok(())
}

#[test]
fn a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped() -> Check {
    let (mut rt, sent) = scene("debugger/mockup")?;
    tap(&mut rt, &format!("{PANE}.control.step-over"))?;
    assert_eq!(asked(&sent), [DebugAsk::Over], "one press, one ask");

    tell(&mut rt, |state| state.status = DebugStatus::Running);
    tap(&mut rt, &format!("{PANE}.control.step-over"))?;
    assert_eq!(asked(&sent).len(), 1, "a running program took a step");
    tap(&mut rt, &format!("{PANE}.control.pause"))?;
    tap(&mut rt, &format!("{PANE}.control.stop"))?;
    assert_eq!(asked(&sent)[1..], [DebugAsk::Pause, DebugAsk::Stop]);
    Ok(())
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "a wider fixed-width font than the Mac's runs the source row under the Variables list, whose value this test then reads as the row's"
)]
fn the_values_of_the_variables_on_the_stop_line_show_after_it() -> Check {
    let (rt, _) = scene("debugger/mockup")?;
    let ends = |line: u32, hint: &str| -> Result<bool, String> {
        Ok(words(&rt, &format!("{PANE}.source.L{line}.value"))?.ends_with(hint))
    };
    assert!(
        ends(18, "self.tokens = 0")?,
        "the stop line shows its variable"
    );
    assert!(
        ends(13, "now = 1731.42s")?,
        "the function's line shows its argument"
    );
    assert!(
        find(&rt, &format!("{PANE}.source.L14.value")).is_err(),
        "a line the stop is not on or in"
    );
    Ok(())
}

#[test]
fn pressing_the_gutter_sets_a_breakpoint_on_that_line_or_takes_the_one_there_away() -> Check {
    let (mut rt, sent) = scene("debugger/mockup")?;
    for (line, shown) in [(16, false), (14, true)] {
        let key = format!("{PANE}.source.L{line}");
        assert_eq!(
            find(&rt, &format!("{PANE}.source.L{line}.breakpoint")).is_ok(),
            shown,
            "line {line} starts {}",
            if shown { "marked" } else { "unmarked" }
        );
        let [x, y, _, h] = find(&rt, &key)?.rect;
        tap_at(&mut rt, (x + 10.0, y + h / 2.0));
    }
    let path = "/work/atlas-api/src/middleware/rate_limit.rs".to_owned();
    let set = Breakpoint {
        path: path.clone(),
        line: 16,
        ..Breakpoint::default()
    };
    assert_eq!(
        asked(&sent),
        [DebugAsk::Break(set), DebugAsk::Unbreak { path, line: 14 }]
    );
    Ok(())
}

/// The colour of the words `said` inside the keyed row.
fn ink(rt: &Window, row: &str, said: &str) -> Result<rune::Color, String> {
    let [x, y, w, h] = find(rt, row)?.rect;
    let inside = |r: &[f32; 4]| {
        let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        cx >= x && cx <= x + w && cy >= y && cy <= y + h
    };
    let words = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting && inside(&e.rect));
    let found = words.into_iter().find(|e| e.text.as_deref() == Some(said));
    found
        .and_then(|e| e.text_color)
        .ok_or_else(|| format!("no {said:?} in {row}"))
}

#[test]
fn a_changed_variable_is_marked_in_the_need_colour_with_what_it_was() -> Check {
    let (rt, _) = scene("debugger/mockup")?;
    let need = {
        let hub = rt.state.hub.try_borrow()?;
        yd_ui::theme::look::colour(hub.model.tokens.need)
    };
    let changed = ink(&rt, &format!("{PANE}.variables.row.var:self.tokens"), "0")?;
    let steady = ink(
        &rt,
        &format!("{PANE}.variables.row.var:self.refill_at"),
        "1772.62s",
    )?;
    assert_eq!(changed, need, "tokens changed from 1 to 0");
    assert_ne!(steady, need, "refill_at did not change");
    Ok(())
}

#[test]
fn pressing_a_frame_moves_every_app_there_and_the_source_follows() -> Check {
    let (mut rt, sent) = scene("debugger/mockup")?;
    assert_eq!(
        words(&rt, &format!("{PANE}.pane-tab-bar"))?,
        "Debugger rate_limit.rs pid 48213 · 5 threads"
    );
    tap(&mut rt, &format!("{PANE}.stack.row.frame:2"))?;
    assert_eq!(asked(&sent), [DebugAsk::Frame { n: 2 }]);
    tell(&mut rt, |state| state.frame = 2);
    assert_eq!(
        words(&rt, &format!("{PANE}.source.state"))?,
        "Reading src/routes/upload.rs"
    );
    let known = {
        let hub = rt.state.hub.try_borrow()?;
        let file = DraftId {
            thread: scenes::thread(),
            path: "/work/atlas-api/src/routes/upload.rs".to_owned(),
        };
        hub.model.wire.drafts.get(&file).is_some()
    };
    assert!(known, "the server is not asked for the text of upload.rs");
    assert_eq!(
        words(&rt, &format!("{PANE}.pane-tab-bar"))?,
        "Debugger upload.rs pid 48213 · 5 threads"
    );
    Ok(())
}

/// Dies with a program that stops out of sight: the line it stands on is drawn in the source,
/// however far down the file, in a short window and on a phone.
#[test]
fn the_line_a_program_stands_on_is_brought_into_sight() -> Check {
    for (name, size) in [
        ("debugger/mockup", (900.0, 330.0)),
        ("debugger/mockup-phone", (402.0, 874.0)),
    ] {
        let (mut rt, _) = sized(name, size)?;
        for (n, line) in [(1, 18), (2, 2), (3, 23)] {
            tell(&mut rt, |state| {
                state.rev += n;
                if let Some(frame) = state.frames.first_mut() {
                    frame.line = line;
                }
            });
            settle(&mut rt, 90, 1.0 / 60.0);
            let [_, top, _, tall] = find(&rt, &format!("{PANE}.source.code"))?.rect;
            let [_, y, _, h] = find(&rt, &format!("{PANE}.source.L{line}"))?.rect;
            assert!(
                y >= top - 1.0 && y + h <= top + tall + 1.0,
                "{name}: line {line} at {y} is not between {top} and {}",
                top + tall
            );
        }
    }
    Ok(())
}

#[test]
fn what_is_typed_in_the_console_and_under_the_watches_goes_to_the_debugger() -> Check {
    let (mut rt, sent) = scene("debugger/mockup")?;
    typed(&mut rt, "eval", "p größe")?;
    typed(&mut rt, "watch", "self.tokens + 1")?;
    let eval = DebugAsk::Eval {
        text: "p größe".to_owned(),
    };
    let watch = DebugAsk::Watch {
        expression: "self.tokens + 1".to_owned(),
        n: None,
    };
    assert_eq!(asked(&sent), [eval, watch]);
    Ok(())
}

#[test]
fn a_watch_is_changed_in_place_and_removed() -> Check {
    let (mut rt, sent) = sized("debugger/mockup", (900.0, 1_400.0))?;
    tap(&mut rt, &format!("{PANE}.watch.row.watch:1"))?;
    tap(
        &mut rt,
        &format!("{PANE}.watch.detail.watch:1.debugger.edit-watch"),
    )?;
    press(&mut rt, Key::Text(" * 2".into()));
    press(&mut rt, Key::Enter);
    settle(&mut rt, 12, 1.0 / 60.0);
    tap(
        &mut rt,
        &format!("{PANE}.watch.detail.watch:1.debugger.remove-watch"),
    )?;
    let changed = DebugAsk::Watch {
        expression: "self.refill_at - now * 2".to_owned(),
        n: Some(1),
    };
    assert_eq!(asked(&sent), [changed, DebugAsk::Unwatch { n: 1 }]);
    Ok(())
}

#[test]
fn a_breakpoint_gets_a_condition_a_line_to_print_and_is_turned_off() -> Check {
    let (mut rt, sent) = sized("debugger/mockup", (900.0, 1_400.0))?;
    let row = "breakpoints.row.bp:src/middleware/rate_limit.rs:14";
    let button = |id: &str| {
        format!("{PANE}.breakpoints.detail.bp:src/middleware/rate_limit.rs:14.debugger.{id}")
    };
    tap(&mut rt, &format!("{PANE}.{row}"))?;
    for (id, text) in [("condition", "now > 3"), ("print", "left {left}")] {
        tap(&mut rt, &button(id))?;
        press(&mut rt, Key::Text(text.into()));
        press(&mut rt, Key::Enter);
        settle(&mut rt, 12, 1.0 / 60.0);
    }
    tap(&mut rt, &button("turn"))?;
    let on = Breakpoint {
        path: "/work/atlas-api/src/middleware/rate_limit.rs".to_owned(),
        line: 14,
        hits: 20,
        ..Breakpoint::default()
    };
    let when = Breakpoint {
        condition: Some("now > 3".to_owned()),
        ..on.clone()
    };
    let print = Breakpoint {
        log: Some("left {left}".to_owned()),
        ..on.clone()
    };
    let off = Breakpoint { off: true, ..on };
    assert_eq!(asked(&sent), [when, print, off].map(DebugAsk::Break));
    Ok(())
}

#[test]
fn opening_a_variable_asks_for_what_it_holds_and_only_when_it_is_not_shown() -> Check {
    let (mut rt, sent) = scene("debugger/mockup")?;
    tell(&mut rt, |state| {
        state.variables.retain(|variable| variable.parent.is_none());
    });
    tap(&mut rt, &format!("{PANE}.variables.row.var:self"))?;
    let expand = DebugAsk::Expand {
        id: "self".to_owned(),
    };
    assert_eq!(asked(&sent), [expand]);
    tell(&mut rt, |state| state.rev += 1);
    tap(
        &mut rt,
        &format!("{PANE}.variables.detail.var:self.debug.fold"),
    )?;
    let fold = DebugAsk::Fold {
        id: "self".to_owned(),
    };
    assert_eq!(asked(&sent).last(), Some(&fold));
    Ok(())
}

/// Dies with a value too long for its column that can be read nowhere.
#[test]
fn a_value_its_row_cuts_is_whole_when_opened() -> Check {
    let (mut rt, _) = scene("debugger/mockup")?;
    tell(&mut rt, |state| {
        let held = state.variables.iter_mut();
        for one in held.filter(|one| one.id == "self.tokens") {
            one.value = "a value of many words é".to_owned();
        }
    });
    settle(&mut rt, 60, 1.0 / 60.0);
    assert_eq!(
        stacked(&rt, &format!("{PANE}.variables.detail.var:self.tokens"))?,
        "Now a value of many words é Watch Attach"
    );
    Ok(())
}

#[test]
fn a_list_that_was_cut_says_so_and_a_press_brings_the_next() -> Check {
    // Tall enough that no list scrolls: a row out of sight is still counted among the words.
    let (mut rt, sent) = sized("debugger/cut", (900.0, 1200.0))?;
    let said = |n: &str| words(&rt, &format!("{PANE}.{n}"));
    assert_eq!(said("variables.cut.0")?, "3 of 140 values · show more");
    assert_eq!(
        said("variables.cut.1")?,
        "2 of 1000 values of self · show more"
    );
    assert_eq!(said("stack.cut.0")?, "4 of 250 frames · show more");
    tap(&mut rt, &format!("{PANE}.variables.cut.1"))?;
    tap(&mut rt, &format!("{PANE}.stack.cut.0"))?;
    let own = DebugAsk::Expand {
        id: "self".to_owned(),
    };
    assert_eq!(asked(&sent), [own, DebugAsk::Frames]);
    let cut = rt.elements().into_iter().filter_map(|e| e.text);
    let cut = cut.filter(|text| text.starts_with("[… newest"));
    assert_eq!(
        cut.collect::<Vec<_>>(),
        ["[… newest 500 of 9500 lines (MAX_LINES 500); older ones are not kept]"]
    );
    Ok(())
}

#[test]
fn a_line_typed_with_nothing_running_starts_it_and_a_bad_one_says_why() -> Check {
    let (mut rt, sent) = scene("debugger/not-started")?;
    for control in [
        "continue",
        "step-over",
        "step-in",
        "step-out",
        "restart",
        "stop",
    ] {
        let shown = find(&rt, &format!("{PANE}.control.{control}"));
        assert!(shown.is_err(), "{control} with nothing started");
    }
    typed(&mut rt, "start", " \"open")?;
    assert_eq!(asked(&sent), [], "a line with an open quote ran");
    let said = stacked(&rt, &format!("{PANE}.source.state"))?;
    assert!(said.contains("quote"), "{said}");
    assert!(said.contains("attach PID"), "names no form: {said}");

    rt.update(|win, _| {
        let start = win
            .edits
            .values_mut()
            .find(|edit| edit.text.contains("open"));
        if let Some(edit) = start {
            edit.clear();
        }
    });
    typed(&mut rt, "start", "cd tools && LEFT=3 seed.py --é 'a b'")?;
    let asked = asked(&sent);
    let [DebugAsk::Launch(launch)] = asked.as_slice() else {
        return Err(format!("{asked:?}").into());
    };
    assert_eq!(
        (
            launch.program.as_str(),
            launch.cwd.as_deref(),
            launch.args.as_slice()
        ),
        (
            "seed.py",
            Some("tools"),
            ["--é".to_owned(), "a b".to_owned()].as_slice()
        )
    );
    assert_eq!(launch.env.get("LEFT").map(String::as_str), Some("3"));
    Ok(())
}

/// Dies with Start running another program than the one typed: a page that scrolls, a window made
/// wider and a program another app ran each put the suggestion over a line left without Return.
#[test]
fn a_typed_line_stays_until_start_and_a_suggestion_follows_what_ran() -> Check {
    use rune::TouchPhase::{Ended, Moved, Started};
    let ran = |line: &'static str| {
        move |state: &mut DebugState| {
            state.status = DebugStatus::Exited;
            state.launch = DebugLaunch::typed(line).ok();
        }
    };
    let line = |rt: &Window| Ok::<_, String>(find(rt, &format!("{PANE}.start.input"))?.text);
    for (name, size) in [
        ("debugger/not-started", (900.0, 700.0)),
        ("debugger/not-started-phone", (402.0, 874.0)),
    ] {
        let (mut rt, sent) = sized(name, size)?;
        for program in ["one.py", "two.py --é"] {
            tell(&mut rt, ran(program));
            assert_eq!(
                line(&rt)?.as_deref(),
                Some(program),
                "{name}: nobody typed yet"
            );
        }
        tap(&mut rt, &format!("{PANE}.start.input"))?;
        rt.update(|win, _| win.edits.values_mut().for_each(rune::TextEdit::clear));
        press(&mut rt, Key::Text("mine.py --é".into()));
        let [x, y, ..] = find(&rt, &format!("{PANE}.source.state"))?.rect;
        tap_at(&mut rt, (x + 4.0, y + 4.0));
        rt.touch(1, Started, x + 40.0, y + 4.0, 0.0);
        for step in 1..=10_u8 {
            let far = 8.0 * f32::from(step);
            rt.touch(1, Moved, x + 40.0, y + 4.0 - far, 0.016 * f64::from(step));
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, Ended, x + 40.0, y - 76.0, 1.0);
        rt.set_viewport((size.0 + 60.0, size.1 - 90.0), 1.0);
        settle(&mut rt, 90, 1.0 / 60.0);
        let typed = Some("mine.py --é");
        assert_eq!(line(&rt)?.as_deref(), typed, "{name}: it moved");
        tell(&mut rt, ran("three.py"));
        assert_eq!(line(&rt)?.as_deref(), typed, "{name}: another ran");
        let start = format!("{PANE}.source.state.start");
        rt.update(|_, tx| tx.scroll_into_view(start.clone()));
        settle(&mut rt, 90, 1.0 / 60.0);
        tap(&mut rt, &start)?;
        let asked = asked(&sent);
        let [DebugAsk::Launch(launch)] = asked.as_slice() else {
            return Err(format!("{name}: {asked:?}").into());
        };
        assert_eq!(launch.program, "mine.py", "{name}");
    }
    Ok(())
}

/// A second chat beside the scenes' own, whose debugger stands as `told` says.
fn other_chat(hub: &mut Hub, told: DebugState) -> ThreadId {
    let id = ThreadId::new("другой");
    let threads = &mut hub.model.wire.threads;
    threads.insert(id.clone(), Thread::new(id.clone()));
    let told = AcpDebugChanged {
        state: Some(Box::new(told)),
        ..AcpDebugChanged::default()
    };
    stand_in::told(&mut hub.model, &id, &told);
    id
}

/// Dies with a line typed for one chat offered, and run, in the next chat the window shows, or
/// lost to its own chat once the person comes back.
#[test]
fn each_chat_keeps_its_own_typed_lines() -> Check {
    let shows = |rt: &mut Window, thread: &ThreadId| {
        let thread = thread.clone();
        rt.update(move |win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                shown::pick(&mut hub, WindowId(0), thread);
            }
        });
        settle(rt, 12, 1.0 / 60.0);
    };
    let line = |rt: &Window| Ok::<_, String>(find(rt, &format!("{PANE}.start.input"))?.text);
    for (name, size) in [
        ("debugger/not-started", (900.0, 700.0)),
        ("debugger/not-started-phone", (402.0, 874.0)),
    ] {
        let (mut rt, sent) = sized(name, size)?;
        shows(&mut rt, &scenes::thread());
        let ran = DebugState {
            launch: DebugLaunch::typed("b.py --é").ok(),
            ..scenes::stands(DebugStatus::Exited)
        };
        let there = other_chat(&mut *rt.state.hub.try_borrow_mut()?, ran);
        for (field, text) in [("start", "a.py --ü"), ("watch", "né"), ("eval", "ü + 1")] {
            let input = format!("{PANE}.{field}.input");
            rt.update(|_, tx| tx.scroll_into_view(input.clone()));
            settle(&mut rt, 90, 1.0 / 60.0);
            tap(&mut rt, &input)?;
            press(&mut rt, Key::Text(text.into()));
        }
        fields::with(&rt.state, SCENE_PANE, |typing| typing.watch = Some(3));

        shows(&mut rt, &there);
        assert_eq!(line(&rt)?.as_deref(), Some("b.py --é"), "{name}: the next");
        let left = rt.state.edits.values().map(|edit| edit.text.as_str());
        let left: Vec<_> = left.filter(|text| !text.is_empty()).collect();
        assert_eq!(left, ["b.py --é"], "{name}");
        let watch = fields::with(&rt.state, SCENE_PANE, |typing| typing.watch);
        assert_eq!(watch.flatten(), None, "{name}: another chat's watch");
        let start = format!("{PANE}.source.state.start");
        rt.update(|_, tx| tx.scroll_into_view(start.clone()));
        settle(&mut rt, 90, 1.0 / 60.0);
        tap(&mut rt, &start)?;
        let asked = asked(&sent);
        let [DebugAsk::Launch(launch)] = asked.as_slice() else {
            return Err(format!("{name}: {asked:?}").into());
        };
        assert_eq!(launch.program, "b.py", "{name}");

        shows(&mut rt, &scenes::thread());
        assert_eq!(line(&rt)?.as_deref(), Some("a.py --ü"), "{name}: back");
        let watch = fields::with(&rt.state, SCENE_PANE, |typing| typing.watch);
        assert_eq!(watch.flatten(), Some(3), "{name}");
        for (field, text) in [(fields::WATCH, "né"), (fields::EVAL, "ü + 1")] {
            let edit = fields::field(&mut rt.state, SCENE_PANE, field);
            assert_eq!(edit.text, text, "{name}: {field}");
        }

        // A command can name the next chat's pane before it was drawn for that chat.
        let next = there.clone();
        rt.update(move |win, tx| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                shown::pick(&mut hub, WindowId(0), next);
            }
            carried(win, tx, debug::ATTACH, &Target::App);
        });
        settle(&mut rt, 12, 1.0 / 60.0);
        assert_eq!(line(&rt)?.as_deref(), Some("attach "), "{name}: asked for");
        shows(&mut rt, &scenes::thread());
        assert_eq!(line(&rt)?.as_deref(), Some("a.py --ü"), "{name}: kept");
    }
    Ok(())
}

/// Dies with the file of another chat's code pane offered as this chat's program.
#[test]
fn a_file_another_chat_reads_is_not_offered_to_run() -> Check {
    let (rt, _) = scene("debugger/not-started")?;
    let mut hub = rt.state.hub.try_borrow_mut()?;
    let window = WindowId(0);
    let there = other_chat(&mut hub, scenes::stands(DebugStatus::Idle));
    let offered = |hub: &mut Hub, thread: &ThreadId, file: Option<&str>| {
        shown::pick(hub, window, thread.clone());
        let mut asks = vec![
            GridMsg::Have {
                window,
                kinds: vec![PaneKind::Chat, PaneKind::Code, PaneKind::Debugger],
                thread: Some(thread.clone()),
            },
            GridMsg::Open {
                window,
                kind: PaneKind::Debugger,
            },
        ];
        if let Some(file) = file {
            asks.push(GridMsg::About {
                window,
                kind: PaneKind::Code,
                thing: Address::new(Kind::File, file)?,
            });
        }
        for change in asks {
            grid::step::step(&mut hub.model.grid, change);
        }
        let mut panes = hub.model.grid.panes.iter();
        let pane = panes.find(|pane| pane.kind == PaneKind::Debugger);
        let pane = pane.ok_or("no debugger")?.id;
        Ok::<_, Box<dyn Error>>(fields::suggested(hub, pane))
    };
    let chat = GridMsg::Show {
        window,
        saved: "chat",
    };
    grid::step::step(&mut hub.model.grid, chat);
    let own = offered(&mut hub, &there, Some("a.py"))?;
    assert_eq!(own.as_deref(), Some("a.py"));
    assert_eq!(offered(&mut hub, &scenes::thread(), None)?, None);
    Ok(())
}

/// Dies with Return bringing back a breakpoint someone removed while its condition was typed, or
/// with a condition another app set in the meantime taken off, or no way out of the field.
#[test]
fn a_breakpoints_field_goes_with_it_and_escape_leaves_it() -> Check {
    let (mut rt, sent) = sized("debugger/mockup", (900.0, 1_400.0))?;
    let bp = "breakpoints.row.bp:src/middleware/rate_limit.rs:14";
    let print = "breakpoints.detail.bp:src/middleware/rate_limit.rs:14.debugger.print";
    let (print, input) = (format!("{PANE}.{print}"), format!("{PANE}.mark.input"));
    tap(&mut rt, &format!("{PANE}.{bp}"))?;
    tap(&mut rt, &print)?;
    find(&rt, &input)?;
    press(&mut rt, Key::Text("né".into()));
    press(&mut rt, Key::Escape);
    settle(&mut rt, 12, 1.0 / 60.0);
    assert!(find(&rt, &input).is_err(), "Escape left the field open");

    tap(&mut rt, &print)?;
    tell(&mut rt, |state| {
        let held = state.breakpoints.iter_mut().find(|held| held.line == 14);
        if let Some(held) = held {
            held.condition = Some("now > 3".to_owned());
        }
    });
    press(&mut rt, Key::Text("né".into()));
    press(&mut rt, Key::Enter);
    let asks = asked(&sent);
    let [DebugAsk::Break(now)] = asks.as_slice() else {
        return Err(format!("{asks:?}").into());
    };
    assert_eq!(now.condition.as_deref(), Some("now > 3"));
    assert_eq!(now.log.as_deref(), Some("né"));

    settle(&mut rt, 12, 1.0 / 60.0);
    tap(&mut rt, &print)?;
    tell(&mut rt, |state| {
        state.rev += 1;
        state.breakpoints.retain(|held| held.line != 14);
    });
    press(&mut rt, Key::Enter);
    assert_eq!(asked(&sent).len(), 1, "the removed breakpoint came back");
    assert!(
        find(&rt, &input).is_err(),
        "the field outlived its breakpoint"
    );
    Ok(())
}

#[test]
fn a_missing_debugger_shows_the_command_that_installs_it_and_the_line_that_ran() -> Check {
    let (rt, _) = scene("debugger/missing")?;
    let said = stacked(&rt, &format!("{PANE}.source.state"))?;
    assert!(
        said.contains("This needs a debugger")
            && said.contains(".venv/bin/python -m pip install debugpy"),
        "{said}"
    );
    let line = rt.state.edits.values().map(|edit| edit.text.as_str());
    assert_eq!(line.collect::<Vec<_>>(), ["tools/seed.py --left 3"]);
    Ok(())
}

#[test]
fn a_yi_with_no_debugger_says_to_update_it_and_offers_nothing_to_press() -> Check {
    let (rt, sent) = scene("debugger/older")?;
    assert_eq!(
        stacked(&rt, &format!("{PANE}.state"))?,
        "This Yi has no debugger Update Yi on this computer"
    );
    assert!(find(&rt, &format!("{PANE}.start.input")).is_err());
    assert_eq!(stand_in::asks(&sent.borrow()), [], "it was asked again");
    Ok(())
}

#[test]
fn a_narrow_pane_holds_every_part_in_one_column_that_scrolls() -> Check {
    let (mut rt, sent) = sized("debugger/mockup-phone", (402.0, 874.0))?;
    let [_, _, wide, _] = find(&rt, PANE)?.rect;
    for part in ["controls", "source.code", "side", "console"] {
        let [x, _, w, _] = find(&rt, &format!("{PANE}.{part}"))?.rect;
        assert!(
            x >= 0.0 && w <= wide && w > 300.0,
            "{part} is {w} wide at {x}"
        );
    }
    let [_, _, w, h] = find(&rt, &format!("{PANE}.control.step-in"))?.rect;
    assert!(
        w >= 44.0 && h >= 36.0,
        "a finger needs more than {w} by {h}"
    );
    tap(&mut rt, &format!("{PANE}.control.step-in"))?;
    assert_eq!(asked(&sent), [DebugAsk::Into]);
    Ok(())
}

/// Gives the scene's stop `n` more frames, as a test's harness puts under the test.
fn deepen(rt: &mut Window, n: u64) {
    tell(rt, |state| {
        state.frames.extend((0..n).map(|line| DebugFrame {
            name: "test::run_test".to_owned(),
            line,
            ..DebugFrame::default()
        }));
    });
}

/// Dies with a page a finger can only drag by its headings: each list took a drag for its own and
/// had nothing to scroll.
#[test]
fn a_finger_on_any_row_scrolls_the_page() -> Check {
    use rune::TouchPhase::{Ended, Moved, Started};
    let (mut rt, _) = sized("debugger/mockup-phone", (402.0, 874.0))?;
    let body = format!("{PANE}.body");
    let at = |rt: &Window| rt.scroll_offset_f64(&body).map(|(_, y)| y).ok_or("no body");
    for (n, row) in [
        "variables.row.var:left",
        "stack.row.frame:3",
        "watch.row.watch:1",
        "breakpoints.row.bp:src/routes/upload.rs:31",
        "threads.row.thread:1",
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("{PANE}.{row}");
        rt.update(|_, tx| tx.scroll_into_view(key.clone()));
        settle(&mut rt, 90, 1.0 / 60.0);
        let [x, y, w, h] = find(&rt, &key)?.rect;
        let (x, y, from) = (x + w / 2.0, y + h / 2.0, at(&rt)?);
        let start = 10.0 * f64::from(u8::try_from(n)?);
        rt.touch(1, Started, x, y, start);
        for step in 1..=10_u8 {
            let time = start + 0.016 * f64::from(step);
            rt.touch(1, Moved, x, y - 8.0 * f32::from(step), time);
            rt.frame(1.0 / 60.0);
        }
        let moved = at(&rt)? - from;
        rt.touch(1, Ended, x, y - 80.0, start + 1.0);
        settle(&mut rt, 90, 1.0 / 60.0);
        assert!(
            moved > 40.0,
            "{row}: the page moved {moved} for a drag of 80"
        );
    }
    Ok(())
}

/// Dies with the watches, the breakpoints and the console pages below the frames of a harness, or
/// with the frame another app picked left out.
#[test]
fn a_page_shows_five_frames_and_a_press_the_rest() -> Check {
    let (mut rt, _) = sized("debugger/mockup-phone", (402.0, 874.0))?;
    let row = |n: u8| format!("{PANE}.stack.row.frame:{n}");
    let fold = format!("{PANE}.stack.fold");
    deepen(&mut rt, 1);
    assert!(find(&rt, &fold).is_err(), "five frames are all of them");
    deepen(&mut rt, 2);
    assert_eq!(words(&rt, &fold)?, "5 of 6 frames · show more");
    deepen(&mut rt, 20);
    settle(&mut rt, 60, 1.0 / 60.0);
    assert!(find(&rt, &row(4)).is_ok() && find(&rt, &row(5)).is_err());
    assert_eq!(words(&rt, &fold)?, "5 of 24 frames · show more");
    let watch = down(&rt, "watch.section")?;
    rt.update(|_, tx| tx.scroll_into_view(fold.clone()));
    settle(&mut rt, 90, 1.0 / 60.0);
    tap(&mut rt, &fold)?;
    settle(&mut rt, 90, 1.0 / 60.0);
    assert!(find(&rt, &row(5)).is_ok(), "the press opened nothing");
    assert!(down(&rt, "watch.section")? > watch);
    assert_eq!(words(&rt, &fold)?, "Show fewer frames");

    let (mut rt, _) = sized("debugger/mockup-phone", (402.0, 874.0))?;
    tell(&mut rt, |state| {
        let frame = |line| DebugFrame {
            line,
            ..DebugFrame::default()
        };
        state.frames.extend((0..96).map(frame));
        (state.frame, state.frames_total) = (6, Some(250));
    });
    settle(&mut rt, 60, 1.0 / 60.0);
    assert!(find(&rt, &row(6)).is_ok() && find(&rt, &row(7)).is_err());
    assert_eq!(words(&rt, &fold)?, "7 of 250 frames · show more");
    assert!(find(&rt, &format!("{PANE}.stack.cut.0")).is_err());
    Ok(())
}

/// Dies with the number of a frame past the tenth cut to "#…".
#[test]
fn a_frames_number_has_room_for_three_digits() -> Check {
    let (rt, _) = sized("debugger/mockup", (1_400.0, 1_400.0))?;
    let row = find(&rt, &format!("{PANE}.stack.row.frame:3"))?.rect;
    let within = |at: &[f32; 4]| at[1] >= row[1] && at[1] < row[1] + row[3];
    let shown = rt.elements().into_iter();
    let mut number = shown.filter(|e| e.text.as_deref() == Some("#3") && within(&e.rect));
    let number = number.next_back().ok_or("no number")?;
    let font = number.text_style.ok_or("no style")?;
    let font = rune::TextStyle::new(font.size, font.weight);
    let view = |font: &rune::TextStyle, _: &mut rune::Cx<rune::TextStyle>| {
        rune::row().child(rune::text("#888").font(*font).key("three"))
    };
    let mut three = Runtime::new(font, view, (400.0, 40.0), Env::new(true, 1.0));
    three.frame(1.0 / 60.0);
    let mut drawn = three.elements().into_iter();
    let three = drawn.find(|e| e.key.as_deref() == Some("three"));
    let (room, wants) = (number.rect[2], three.ok_or("no words")?.rect[2]);
    assert!(room >= wants, "{room} for the {wants} of #888");
    Ok(())
}

/// Dies with a long name that leaves no room for what the program is doing.
#[test]
fn a_narrow_header_says_how_the_program_stands() -> Check {
    let (mut rt, _) = sized("debugger/mockup-phone", (335.0, 700.0))?;
    tell(&mut rt, |state| {
        state.program = "shop-9e1c5dbb9c5a11aa".to_owned();
    });
    let header = format!("{PANE}.pane-header");
    let shown = rt.elements().into_iter();
    let mut stands = shown.filter(|e| e.text.as_deref() == Some("paused"));
    let stands = stands.next_back().ok_or("no words")?.rect;
    let [x, _, w, _] = find(&rt, &header)?.rect;
    assert!(
        stands[2] > 30.0 && stands[0] + stands[2] <= x + w,
        "{stands:?}"
    );
    Ok(())
}

/// Dies with the words of a box a finger fills at the top of it, half a line over its prompt.
#[test]
fn typed_words_stand_in_the_middle_of_their_box() -> Check {
    for (scene, field) in [
        ("debugger/mockup-phone", "eval"),
        ("debugger/mockup-phone", "watch"),
        ("debugger/not-started-phone", "start"),
    ] {
        let (rt, _) = sized(scene, (402.0, 874.0))?;
        let [_, _, _, h] = find(&rt, &format!("{PANE}.{field}.input"))?.rect;
        let inset = find(&rt, &format!("{PANE}.{field}.input"))?.inset;
        assert!(h >= 33.0, "{field}: {h} is small for a finger");
        let line = h - inset[1] - inset[3];
        assert!(
            (inset[1] - inset[3]).abs() < 0.5 && line < 20.0,
            "{field}: {inset:?} in {h}"
        );
    }
    Ok(())
}

/// Dies with a phone's user scrolling past every thread to see one value.
#[test]
fn on_a_phone_the_values_follow_the_source_and_the_threads_come_last() -> Check {
    let (rt, _) = sized("debugger/mockup-phone", (402.0, 874.0))?;
    let parts = ["variables", "stack", "watch", "breakpoints", "threads"];
    let mut last = down(&rt, "source.code")?;
    for part in parts {
        let at = down(&rt, &format!("{part}.section"))?;
        assert!(at > last, "{part} at {at} is not under {last}");
        last = at;
    }
    Ok(())
}

/// Dies with a large empty space under an opened row, or its detail cut.
#[test]
fn a_list_is_as_tall_as_its_rows_and_what_is_open_under_one() -> Check {
    for (name, size, next) in [
        ("debugger/mockup", (1_400.0, 1_400.0), "watch"),
        ("debugger/mockup-phone", (402.0, 874.0), "stack"),
    ] {
        let (mut rt, _) = sized(name, size)?;
        // The list springs to its height.
        settle(&mut rt, 60, 1.0 / 60.0);
        let rows = find(&rt, &format!("{PANE}.variables.stack"))?.rect;
        let [_, y, _, h] = find(&rt, &format!("{PANE}.variables.detail.var:self.tokens"))?.rect;
        let under = find(&rt, &format!("{PANE}.{next}.section"))?.rect[1];
        assert!(
            h > 20.0 && y + h <= under,
            "{name}: {h} at {y}, {next} at {under}"
        );
        let empty = under - (rows[1] + rows[3]);
        assert!(
            (0.0..12.0).contains(&empty),
            "{name}: {empty} empty over {next}"
        );
    }
    Ok(())
}

/// Dies with a breakpoint no program can stop at saying nothing until its row is opened, or
/// nothing at all while no program runs.
#[test]
fn a_row_says_why_a_breakpoint_is_not_set() -> Check {
    let (mut rt, _) = sized("debugger/mockup", (1_400.0, 1_400.0))?;
    tell(&mut rt, |state| {
        state.status = DebugStatus::Exited;
        if let Some(mark) = state.breakpoints.iter_mut().find(|mark| mark.line == 14) {
            (mark.hits, mark.condition) = (0, Some("n > 3".to_owned()));
            mark.unbound = Some("no code on line 14".to_owned());
        }
    });
    let shown = rt.state.hub.try_borrow()?;
    let held = shown.model.wire.debugs.get(&scenes::thread());
    let marks = rows::breakpoints(&held.ok_or("no debugger")?.view);
    let id = "bp:src/middleware/rate_limit.rs:14";
    let row = marks.find(&yd_core::ids::RowId::new(id));
    let says = row.and_then(|row| row.words("says"));
    assert_eq!(says, Some("when n > 3 · no code on line 14"));
    Ok(())
}

/// Dies with an arrow on a line of a file that may be newer than the program, or no word of why
/// there is none, on the Mac and on a phone.
#[test]
fn a_frame_with_no_known_line_draws_no_arrow_and_says_why_once() -> Check {
    let why = "its file may be newer than the program; build or start it again";
    for (name, size) in [
        ("debugger/mockup", (1_400.0, 1_400.0)),
        ("debugger/mockup-phone", (402.0, 1_400.0)),
    ] {
        let (mut rt, _) = sized(name, size)?;
        tell(&mut rt, |state| {
            state.rev += 1;
            for frame in state.frames.iter_mut().take(2) {
                (frame.line, frame.unbound) = (0, Some(why.to_owned()));
            }
        });
        settle(&mut rt, 60, 1.0 / 60.0);
        assert_eq!(
            stacked(&rt, &format!("{PANE}.source.state"))?,
            format!("No known line in rate_limit.rs {why}"),
            "{name}"
        );
        assert!(find(&rt, &format!("{PANE}.source.code")).is_err(), "{name}");
        let row = words(&rt, &format!("{PANE}.stack.row.frame:0"))?;
        assert!(row.ends_with(" rate_limit.rs"), "{name}: {row}");
        let shown = rt.state.hub.try_borrow()?;
        let held = shown.model.wire.debugs.get(&scenes::thread());
        let view = &held.ok_or("no debugger")?.view;
        let path = view
            .state
            .frames
            .first()
            .and_then(|frame| frame.path.as_deref());
        assert_eq!(source::stopped(view, path.ok_or("no path")?), None);
    }
    Ok(())
}

#[test]
fn a_running_program_is_attached_to_from_the_pane() -> Check {
    let (mut rt, sent) = scene("debugger/not-started")?;
    tap(&mut rt, &format!("{PANE}.source.state.attach"))?;
    settle(&mut rt, 12, 1.0 / 60.0);
    press(&mut rt, Key::Text("4821".into()));
    press(&mut rt, Key::Enter);
    assert_eq!(asked(&sent), [DebugAsk::Attach { pid: 4821 }]);
    Ok(())
}

#[test]
fn a_key_that_continues_starts_a_program_when_none_runs() -> Check {
    let (mut rt, sent) = scene("debugger/not-started")?;
    rt.update(|win, tx| {
        carried(win, tx, debug::CONTINUE, &Target::App);
    });
    settle(&mut rt, 12, 1.0 / 60.0);
    assert_eq!(asked(&sent), []);
    assert!(
        rt.state.edits.values().any(|edit| edit.focused),
        "nothing to type in"
    );
    // Incident: the keyboard came first and the line stayed empty, so " --é" alone was run.
    tell(&mut rt, |state| {
        state.status = DebugStatus::Exited;
        state.launch = Some(DebugLaunch {
            program: "take.py".to_owned(),
            ..DebugLaunch::default()
        });
    });
    rt.update(|win, tx| {
        win.edits.clear();
        carried(win, tx, debug::CONTINUE, &Target::App);
    });
    settle(&mut rt, 12, 1.0 / 60.0);
    press(&mut rt, Key::Text(" --é".into()));
    press(&mut rt, Key::Enter);
    let launch = DebugLaunch {
        program: "take.py".to_owned(),
        args: vec!["--é".to_owned()],
        ..DebugLaunch::default()
    };
    assert_eq!(asked(&sent), [DebugAsk::Launch(launch)]);
    let (mut rt, sent) = scene("debugger/mockup")?;
    rt.update(|win, tx| {
        carried(win, tx, debug::CONTINUE, &Target::App);
    });
    assert_eq!(asked(&sent), [DebugAsk::Continue]);
    Ok(())
}

/// Dies with a key or a row of the command box that does nothing and says nothing, as F10 did
/// with no program paused.
#[test]
fn a_command_with_nothing_to_do_says_why() -> Check {
    use DebugStatus::{Building, Idle, Paused, Running};
    let (mut rt, _) = scene("debugger/mockup")?;
    let (still, none) = (Some("Nothing is paused"), Some("Nothing is being debugged"));
    let (on, off) = (Some("It is not paused"), Some("Nothing is running"));
    let early = Some("It is still building");
    for (status, said) in [
        (Paused, [None, off, None, None, None]),
        (Running, [on, None, still, None, None]),
        // Continue asks what to start.
        (Idle, [None, off, still, none, none]),
        (Building, [on, off, still, early, None]),
    ] {
        tell(&mut rt, |state| state.status = status.clone());
        let win = &rt.state;
        let hub = win.hub.try_borrow()?;
        let asks = [
            debug::CONTINUE,
            debug::PAUSE,
            debug::STEP_OVER,
            debug::RESTART,
            debug::STOP,
        ];
        let whys = asks.map(|ask| why(&hub, win.window, ask, &Target::App));
        assert_eq!(whys, said, "{status:?}");
    }
    Ok(())
}

#[test]
fn only_a_paused_program_can_be_stepped_and_only_a_started_one_restarted() {
    let can = |status: DebugStatus| {
        let controls = [
            Control::Go,
            Control::StepOver,
            Control::Restart,
            Control::Stop,
        ];
        controls.map(|control| asks(control, &status))
    };
    let (on, over) = (Some(DebugAsk::Continue), Some(DebugAsk::Over));
    let (again, stop) = (Some(DebugAsk::Restart), Some(DebugAsk::Stop));
    assert_eq!(
        can(DebugStatus::Paused),
        [on, over, again.clone(), stop.clone()]
    );
    let running = [Some(DebugAsk::Pause), None, again.clone(), stop.clone()];
    assert_eq!(can(DebugStatus::Running), running);
    assert_eq!(can(DebugStatus::Exited), [None, None, again, None]);
    assert_eq!(can(DebugStatus::Building), [None, None, None, stop]);
    assert_eq!(can(DebugStatus::Idle), [None, None, None, None]);
}

#[test]
fn every_row_of_the_stop_belongs_to_the_list_that_draws_it() -> Check {
    let AcpDebugChanged { state, .. } = scenes::stop();
    let mut view = yd_core::reduce::debug::DebugView::default();
    view.state = *state.ok_or("no state")?;
    for (id, kind) in [
        ("var:self", yd_core::kind::Kind::Variable),
        ("watch:1", yd_core::kind::Kind::Variable),
        ("frame:0", yd_core::kind::Kind::StackFrame),
        (
            "bp:src/routes/upload.rs:31",
            yd_core::kind::Kind::Breakpoint,
        ),
    ] {
        assert!(
            rows::find(&view, &yd_core::ids::RowId::new(id)).is_some(),
            "{id}"
        );
        assert_eq!(desc::of_row(id).map(|desc| desc.kind), Some(kind));
    }
    let own = rows::find(&view, &yd_core::ids::RowId::new("var:self.tokens"));
    let own = own.ok_or("no tokens")?;
    assert_eq!(own.words("shown_type"), Some("u32 · was 1"));
    assert_eq!(
        (own.tone, own.get("open")),
        (Some(Tone::Need), Some(&Value::Flag(false)))
    );
    Ok(())
}
