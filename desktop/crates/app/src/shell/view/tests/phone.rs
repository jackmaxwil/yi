//! A phone's window, 390 by 844: one pane at a time, a bar that keeps the two panels used
//! last, and All, which says of each recorded session the panels its own lines call for.

use yd_core::ids::{AgentId, ThreadId};
use yd_core::pane::PaneKind::{self, Agents, Changes, Chat, Code, Files, IPython, Terminal, Trace};
use yd_panes::chat::pane::child::open_spawned;
use yd_ui::grid_view::view::{narrow, show_pane};
use yd_ui::pane::Stage;

use super::ipython::made;
use super::*;

const SIZE: (f32, f32) = (390.0, 844.0);

macro_rules! recorded {
    ($($name:literal),+ $(,)?) => {
        [$(($name, include_str!(concat!("../../../../../../fixtures/wire/", $name, ".jsonl")))),+]
    };
}

/// Every recording under `fixtures/wire`. Its nineteenth file, `ask-goal.reply`, is the model
/// cassette `ask-goal` was made from, not a session.
const RECORDED: [(&str, &str); 18] = recorded![
    "approval-allow",
    "approval-reject",
    "ask-goal",
    "child-ask",
    "child-turn",
    "empty-list",
    "kernel-cells",
    "lists",
    "pin",
    "plan-groups",
    "plan-life",
    "plan-steps",
    "plan-tree",
    "resume",
    "session-tree",
    "stored-list",
    "tools-turn",
    "turn",
];

/// A phone's window over a whole recording, the session it made shown, as the phone app
/// sets one up: the chat alone, phone tokens, narrow.
fn phone(recording: &str) -> Result<Runtime<Win>, Box<dyn Error>> {
    phone_to(recording, usize::MAX)
}

/// [`phone`] over the first `to` lines of the recording.
fn phone_to(recording: &str, to: usize) -> Result<Runtime<Win>, Box<dyn Error>> {
    phone_in(recording, to, SIZE)
}

/// [`phone_to`] in a window of `size`.
pub(super) fn phone_in(
    recording: &str,
    to: usize,
    size: (f32, f32),
) -> Result<Runtime<Win>, Box<dyn Error>> {
    let win = root::init();
    {
        let mut hub = win.hub.try_borrow_mut()?;
        play(&mut hub.model, &lines(recording, 0, to))?;
        if let Ok(thread) = made(recording) {
            yd_ui::shown::pick(&mut hub, root::MAIN, thread);
        }
        root::blank(&mut hub, root::MAIN);
        hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
        // A phone whose host serves nothing of its own: only what its wire fills.
        hub.model.wire.served = Some(PaneKind::WIRED.to_vec());
        hub.stage = Stage::View(yd_panes::compact::view);
        narrow::set(&mut hub, root::MAIN, true);
    }
    let mut runtime = Runtime::new(win, root::view, size, Env::new(true, 1.0));
    runtime.poll = Some(root::poll);
    runtime.on_key = Some(root::on_key);
    rest(&mut runtime);
    Ok(runtime)
}

/// The kind the window is filled with.
fn filled(runtime: &Runtime<Win>) -> Result<Option<PaneKind>, Box<dyn Error>> {
    let hub = runtime.state.hub.try_borrow()?;
    let grid = &hub.model.grid;
    Ok(grid.fills(root::MAIN).and_then(|pane| grid.kind(pane)))
}

/// Every phone's bar, in every session, on every host.
const BAR: [&str; 5] = ["chat", "changes", "terminal", "web", "all"];

/// The bar's buttons, left to right, by the last part of their keys.
fn bar(runtime: &Runtime<Win>) -> Vec<String> {
    let shown = runtime.elements();
    let mut buttons: Vec<(f32, String)> = shown
        .iter()
        .filter(|e| !e.exiting && e.role == "tab")
        .filter_map(|e| {
            Some((
                e.rect[0],
                e.key.as_deref()?.strip_prefix("narrow.bar.")?.to_owned(),
            ))
        })
        .collect();
    buttons.sort_by(|a, b| a.0.total_cmp(&b.0));
    buttons.into_iter().map(|(_, slug)| slug).collect()
}

/// The panels All draws as tiles: the ones with something to show.
fn tiles(runtime: &Runtime<Win>) -> Vec<PaneKind> {
    let shown = runtime.elements();
    let tile = |e: &&ElementInfo| !e.exiting && e.role == "button";
    let named = shown.iter().filter(tile).filter_map(|e| {
        let nothing = e.label.as_deref()?.ends_with("nothing to show yet");
        let slug = e.key.as_deref()?.strip_prefix("narrow.all.")?;
        PaneKind::from_slug(slug).filter(|_| !nothing)
    });
    named.collect()
}

fn title(runtime: &Runtime<Win>) -> Result<String, Box<dyn Error>> {
    let shown = runtime.elements();
    let title = by_key(&shown, "narrow.title").ok_or("no title")?;
    Ok(title.text.clone().unwrap_or_default())
}

/// Dies with the session's raw id across the top row: a session the server has not named yet
/// is New chat, then the first words it was sent.
#[test]
fn a_session_with_no_name_yet_is_called_by_its_first_words() -> Check {
    let recording = include_str!("../../../../../../fixtures/wire/turn.jsonl");
    assert_eq!(
        title(&phone_to(recording, 4)?)?,
        "New chat",
        "made, sent nothing"
    );
    assert_eq!(
        title(&phone_to(recording, 5)?)?,
        "hello",
        "its prompt on the way"
    );
    assert_eq!(title(&phone(recording)?)?, "hello", "answered, never named");
    Ok(())
}

/// Dies with a panel greyed out of All because nothing is in it yet, or the Mac app's window
/// sending a tile to the Mac app: every panel is a tile, empty or not.
#[test]
fn each_recording_ends_on_a_phone_whose_all_tiles_every_panel_it_can_open() -> Check {
    for (name, recording) in RECORDED {
        let mut runtime = phone(recording)?;
        assert_eq!(filled(&runtime)?, Some(Chat), "{name}: the chat fills it");
        assert_eq!(bar(&runtime), BAR, "{name}: the bar");
        tap(&mut runtime, "narrow.bar.all")?;
        let tiles = tiles(&runtime);
        for kind in [Chat, Agents, IPython, Terminal] {
            assert!(tiles.contains(&kind), "{name}: no {kind:?} tile: {tiles:?}");
        }
        // The host serves only what the wire fills: every other panel's tile says it needs
        // the Mac app.
        let shown = runtime.elements();
        let mut said: Vec<&str> = shown
            .iter()
            .filter_map(|e| e.label.as_deref())
            .filter(|l| l.contains(yd_panes::compact::MAC_APP))
            .filter_map(|l| l.split(", ").next())
            .collect();
        said.sort_unstable();
        let mut lacks: Vec<&str> = PaneKind::ALL
            .iter()
            .filter(|kind| !PaneKind::WIRED.contains(kind))
            // Nothing fills it, the Mac app neither, so it has no tile.
            .filter(|kind| **kind != PaneKind::Remote)
            .map(|kind| kind.title())
            .collect();
        lacks.sort_unstable();
        assert_eq!(said, lacks, "{name}: the tiles that need the Mac app");
    }
    Ok(())
}

/// Dies with nothing filling after Code's tile, or on any frame once `Fill` is said of the
/// pane that fills, and with a tab gone or moved by a panel opened from All.
#[test]
fn a_tile_fills_the_window_and_moves_no_tab() -> Check {
    let mut runtime = unframed_at("shell/narrow-all-fed", SIZE)?;
    rest(&mut runtime);
    tap(&mut runtime, "narrow.all.code")?;
    assert_eq!(filled(&runtime)?, Some(Code));
    assert_eq!(bar(&runtime), BAR, "Code has no tab");
    tap(&mut runtime, "narrow.bar.chat")?;
    // `Fill` said of the pane that fills gives the grid back: no frame may say it again.
    for frame in 0..3 {
        assert_eq!(filled(&runtime)?, Some(Chat), "frame {frame}");
        runtime.frame(1.0 / 60.0);
    }
    tap(&mut runtime, "narrow.bar.changes")?;
    tap(&mut runtime, "narrow.bar.changes")?;
    assert_eq!(filled(&runtime)?, Some(Changes));
    Ok(())
}

/// Dies with nothing filling the window when a pane opened is not filled again. Whether the grid
/// has room for every kind at a phone's size was the question; it has.
#[test]
fn every_kind_of_panel_opens_and_fills_a_phones_window() -> Check {
    let mut runtime = unframed_at("shell/narrow-approval", SIZE)?;
    rest(&mut runtime);
    for kind in PaneKind::ALL {
        runtime.update(|win, tx| {
            show_pane(win, tx, *kind);
        });
        rest(&mut runtime);
        assert_eq!(filled(&runtime)?, Some(*kind));
    }
    Ok(())
}

/// The child's id in `child-ask`, from its `_yi/subagent_update` lines.
const CHILD: &str = "sub-655c3f0b";

/// Dies with no pane filling the window once the child's chat opens, when nothing fills it
/// again after the grid's layout changed.
#[test]
fn a_childs_conversation_opens_over_the_chat_and_back_is_its_parents() -> Check {
    let (_, recording) = RECORDED[3];
    let mut runtime = phone(recording)?;
    let own = title(&runtime)?;
    let thread = made(recording)?;
    runtime.update(move |win, tx| open_spawned(win, tx, &thread, &AgentId::new(CHILD)));
    rest(&mut runtime);
    assert_eq!(filled(&runtime)?, Some(Chat), "a chat, the child's");
    assert_ne!(title(&runtime)?, own, "the top row names the child");
    assert_eq!(bar(&runtime), BAR, "a conversation has no tab");
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(title(&runtime)?, own, "back is the parent's chat");
    assert!(live(&runtime, "narrow.bar"), "not the thread list");
    Ok(())
}

/// Dies with a thread picked from the list opening on anything but its chat, or its bar another.
#[test]
fn a_thread_picked_opens_on_its_chat_over_the_same_bar() -> Check {
    let mut runtime = unframed_at("shell/narrow-all", SIZE)?;
    rest(&mut runtime);
    tap(&mut runtime, "narrow.bar.chat")?;
    tap(&mut runtime, "narrow.back")?;
    let other = "shell.thread.migrate-sessions-to-uuids.sidebar-row";
    tap(&mut runtime, other)?;
    assert_eq!(title(&runtime)?, "Migrate sessions to UUIDs");
    assert_eq!(filled(&runtime)?, Some(Chat));
    assert_eq!(bar(&runtime), BAR, "another session's bar");
    Ok(())
}

/// One finger from `from` to `to` along the middle of the window, lifted there.
fn swipe(runtime: &mut Runtime<Win>, from: f32, to: f32) {
    use rune::TouchPhase::{Ended, Moved, Started};
    let (y, steps) = (SIZE.1 / 2.0, 8_u8);
    runtime.touch(1, Started, from, y, 0.0);
    for step in 1..=steps {
        let x = from + (to - from) * f32::from(step) / f32::from(steps);
        runtime.touch(1, Moved, x, y, f64::from(step) * 0.02);
        runtime.frame(1.0 / 60.0);
    }
    runtime.touch(1, Ended, to, y, 0.2);
    rest(runtime);
}

/// Dies with a swipe from the left doing other than the back arrow (nothing on All or a bar tab,
/// the list from a chat), or a swipe from the right not moving to the bar's next tab.
#[test]
fn a_swipe_in_from_the_left_is_back_and_from_the_right_the_next_tab() -> Check {
    let mut runtime = unframed_at("shell/narrow-all-fed", SIZE)?;
    rest(&mut runtime);
    assert!(live(&runtime, "narrow.all"), "it starts on All");
    swipe(&mut runtime, 2.0, 160.0);
    assert!(live(&runtime, "narrow.all"), "All has no back");
    tap(&mut runtime, "narrow.bar.chat")?;
    // A finger is in the view's points, as an element's rectangle is.
    let wide = SIZE.0 / runtime.zoom();
    swipe(&mut runtime, wide - 2.0, wide - 160.0);
    assert_eq!(filled(&runtime)?, Some(Changes), "the tab after Chat");
    swipe(&mut runtime, 2.0, 160.0);
    assert_eq!(filled(&runtime)?, Some(Changes), "a tab has no back");
    tap(&mut runtime, "narrow.bar.chat")?;
    swipe(&mut runtime, 100.0, 260.0);
    assert_eq!(
        filled(&runtime)?,
        Some(Chat),
        "a swipe from the middle is no edge's"
    );
    swipe(&mut runtime, 2.0, 160.0);
    assert!(
        live(&runtime, "narrow.threads"),
        "a chat's back is the list"
    );
    Ok(())
}

/// The pane the window is filled with.
fn filling(runtime: &Runtime<Win>) -> Result<Option<yd_core::ids::PaneId>, Box<dyn Error>> {
    Ok(runtime.state.hub.try_borrow()?.model.grid.fills(root::MAIN))
}

/// The dots drawn, by key. Chat's is the session waiting, not news, and is left out.
fn dots(runtime: &Runtime<Win>) -> Vec<String> {
    let shown = runtime.elements();
    let live = shown.iter().filter(|e| !e.exiting);
    let keys = live.filter_map(|e| e.key.clone());
    let dot = |key: &String| key.ends_with(".dot") && key != "narrow.bar.chat.dot";
    keys.filter(dot).collect()
}

/// The first line of `child-ask` that tells of its child agent is its 95th.
const BEFORE_CHILD: usize = 90;

/// Dies with no dot anywhere when nothing marks a panel that arrived behind the fill.
#[test]
fn a_panel_that_arrives_behind_the_fill_carries_a_dot_until_it_is_in_front() -> Check {
    let (_, recording) = RECORDED[3];
    let mut runtime = phone_to(recording, BEFORE_CHILD)?;
    runtime.update(|win, tx| {
        show_pane(win, tx, Trace);
    });
    rest(&mut runtime);
    assert_eq!(dots(&runtime), [""; 0], "nothing has arrived");
    feed(&mut runtime, recording, BEFORE_CHILD, usize::MAX);
    assert_eq!(filled(&runtime)?, Some(Trace), "what arrives takes nothing");
    assert_eq!(bar(&runtime), BAR, "Trace came by no bar or All");
    assert_eq!(
        dots(&runtime),
        ["narrow.bar.all.dot"],
        "Agents has no button"
    );
    tap(&mut runtime, "narrow.bar.all")?;
    assert_eq!(
        dots(&runtime),
        ["narrow.all.agents.dot"],
        "its tile says which"
    );
    tap(&mut runtime, "narrow.all.agents")?;
    assert_eq!(filled(&runtime)?, Some(Agents));
    assert_eq!(dots(&runtime), [""; 0], "in front, it is seen");
    tap(&mut runtime, "narrow.bar.chat")?;
    assert_eq!(dots(&runtime), [""; 0], "and stays seen behind");
    Ok(())
}

/// Dies with no session switch on a file's code pane when any pane about a thing is taken for
/// a child's conversation, whose top row names the child.
#[test]
fn a_code_pane_about_a_file_is_a_panel() -> Check {
    use yd_core::address::uri::Address;
    use yd_core::kind::Kind;
    let mut runtime = unframed_at("shell/narrow-approval", SIZE)?;
    rest(&mut runtime);
    let file = Address::new(Kind::File, "src/main.rs")?;
    runtime.update(move |win, tx| yd_ui::grid_view::beside::show(win, tx, &file, None, false));
    rest(&mut runtime);
    assert_eq!(filled(&runtime)?, Some(Code));
    let shown = runtime.elements();
    assert!(
        by_key(&shown, "narrow.session").is_some(),
        "the session's own panel"
    );
    Ok(())
}

/// Dies with nothing filling the window when `Fill` is said of the pane that fills it: the
/// key and the menu say it, and it toggles.
#[test]
fn fill_said_of_the_pane_that_fills_a_narrow_window_does_nothing() -> Check {
    use yd_ui::grid_view::view::{Act, act};
    let mut runtime = unframed_at("shell/narrow-approval", SIZE)?;
    rest(&mut runtime);
    let chat = filling(&runtime)?.ok_or("nothing fills")?;
    runtime.update(move |win, tx| act(win, tx, Act::Fill(chat)));
    assert_eq!(filling(&runtime)?, Some(chat));
    Ok(())
}

/// The iPhone 17 Pro the owner read real sessions on, 402 points wide.
const PRO: (f32, f32) = (402.0, 874.0);

fn recording(name: &str) -> Result<&'static str, Box<dyn Error>> {
    let found = RECORDED.iter().find(|(named, _)| *named == name);
    Ok(found.ok_or_else(|| format!("no recording {name}"))?.1)
}

/// The live element whose key ends with `ends`.
fn ending<'a>(shown: &'a [ElementInfo], ends: &str) -> Option<&'a ElementInfo> {
    let live = shown.iter().filter(|e| !e.exiting);
    live.into_iter()
        .find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(ends)))
}

/// Dies with the real `git … && printf …` command drawn 97 points wide beside a 95-point
/// result, the verb and the result columns sized for a Mac: the command has the row to itself.
#[test]
fn a_phones_tool_row_is_the_command_and_not_what_it_printed() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let row = ending(&shown, ".step.t1").ok_or("no row for the git command")?;
    let command = ending(&shown, ".step.t1.target").ok_or("no command")?;
    let room = row.rect[0] + row.rect[2] - command.rect[0];
    assert!(
        command.rect[2] >= room - 14.0,
        "the command has {:?} of the {room} after the icon",
        command.rect
    );
    let short = row_text(&shown, &row_key(&shown, ".step.t8")?)?;
    assert_eq!(short.trim(), "git diff", "what it printed is in the step");
    Ok(())
}

fn row_key(shown: &[ElementInfo], ends: &str) -> Result<String, Box<dyn Error>> {
    let row = ending(shown, ends).ok_or_else(|| format!("no {ends}"))?;
    Ok(row.key.clone().unwrap_or_default())
}

/// Dies with `Ran`, `Read` and `Edited` drawn beside their icons: the icon says the verb, the
/// row's label still says it to a screen reader, and a tool with no icon keeps its name.
#[test]
fn a_phones_tool_row_starts_at_its_icon_and_says_the_verb_only_in_its_label() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    for (step, said) in [
        ("t1", "Open Ran"),
        ("t2", "Open Read"),
        ("t4", "Open ipython"),
        ("t7", "Open Edited"),
    ] {
        let row = ending(&shown, &format!(".step.{step}")).ok_or("no row")?;
        assert_eq!(row.label.as_deref(), Some(said));
        let verb = ending(&shown, &format!(".step.{step}.verb"));
        assert!(verb.is_none(), "{step} draws {:?}", verb.map(|v| &v.text));
    }
    // A `todo` call is drawn as the TODO table, so the tool with no icon is a made-up one.
    let unknown = recording("child-turn")?.replace(r#""todo""#, r#""lookup""#);
    let runtime = phone_in(&unknown, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let mut verbs = shown.iter().filter(|e| {
        let key = e.key.as_deref().unwrap_or_default();
        key.contains(".step.") && key.ends_with(".verb")
    });
    assert!(verbs.any(|e| e.text.as_deref() == Some("lookup")));
    Ok(())
}

/// Dies with the child named "Sleeper", its host name in sentence case: a phone's row has no
/// Now column, so the name is what the child was given to run.
#[test]
fn a_phones_child_row_says_what_the_child_ran() -> Check {
    let runtime = phone_in(recording("child-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let name = ending(&shown, ".spawned.sub-cbcfaa6f.name").ok_or("no child row")?;
    let ran = name.text.as_deref().unwrap_or_default();
    assert!(ran.starts_with("Run the bash command `sleep 25"), "{ran:?}");
    let row = ending(&shown, ".spawned.sub-cbcfaa6f").ok_or("no child row")?;
    assert_eq!(row.label.as_deref(), Some("Open Sleeper's chat"));
    Ok(())
}

/// Dies with the row reading `Starting`, a Stop and a clock a day on, under a `Note` row that
/// says `[subagent sleeper (sub-cbcfaa6f) interrupted]` verbatim, the end its notice alone told.
#[test]
fn a_child_whose_end_came_only_as_its_notice_reads_stopped_with_its_clock_still() -> Check {
    let whole = recording("child-turn")?;
    let cut = crate::shell::view::scenes::told_only();
    assert_eq!(cut.lines().count(), whole.lines().count());
    let exit = crate::shell::view::scenes::EXIT;
    assert_eq!(
        whole.matches(exit).count(),
        3,
        "two updates and the trail say it"
    );
    assert!(!cut.contains(exit), "none says it now");
    let mut runtime = phone_in(&cut, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let state = ending(&shown, ".spawned.sub-cbcfaa6f.state").ok_or("no child row")?;
    assert_eq!(state.text.as_deref(), Some("Stopped"));
    assert!(
        ending(&shown, ".spawned.sub-cbcfaa6f.stop").is_none(),
        "a Stop on a stopped child"
    );
    let said = shown
        .iter()
        .filter_map(|e| e.label.as_deref().or(e.text.as_deref()));
    let leaked: Vec<&str> = said.filter(|words| words.contains("[subagent ")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    let time = |runtime: &Runtime<Win>| {
        let shown = runtime.elements();
        ending(&shown, ".spawned.sub-cbcfaa6f.time").and_then(|e| e.text.clone())
    };
    let before = time(&runtime);
    drop(shown);
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let later = yd_core::ids::Millis(hub.model.now.0.saturating_add(86_400_000));
            yd_core::msg::step(&mut hub.model, yd_core::msg::Msg::Tick(later));
        }
    });
    rest(&mut runtime);
    assert_eq!(time(&runtime), before, "a day on, the clock moved");
    Ok(())
}

/// Dies with `No such child · Starting`, a Stop and a running clock: the recording asks for a
/// child the server does not hold, and its refusal is the server's last word on it.
#[test]
fn a_child_the_server_does_not_hold_reads_ended_with_no_stop() -> Check {
    let runtime = phone_in(recording("child-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let state = ending(&shown, ".spawned.no-such-child.state").ok_or("no row")?;
    assert_eq!(state.text.as_deref(), Some("Ended"));
    assert!(ending(&shown, ".spawned.no-such-child.stop").is_none());
    Ok(())
}

/// An element's place: left, top, width, height.
type Rect = [f32; 4];

/// The bar's buttons, left to right, and the bar.
fn tabs(runtime: &Runtime<Win>) -> Result<(Vec<Rect>, Rect), Box<dyn Error>> {
    let shown = runtime.elements();
    let bar = ending(&shown, "narrow.bar").ok_or("no bar")?.rect;
    let mut tabs: Vec<Rect> = shown
        .iter()
        .filter(|e| !e.exiting && e.role == "tab")
        .map(|e| e.rect)
        .collect();
    tabs.sort_by(|a, b| a[0].total_cmp(&b[0]));
    Ok((tabs, bar))
}

/// Dies with `["chat", "changes", "terminal", "all"]`, a tab gone with what the host sends: this
/// one serves no browser. The five are a fifth of the bar each, as an iOS tab bar's are.
#[test]
fn the_bar_is_five_tabs_a_fifth_of_it_each_whatever_the_host_offers() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    assert_eq!(bar(&runtime), BAR);
    let (tabs, bar) = tabs(&runtime)?;
    for tab in &tabs {
        assert!((tab[2] - bar[2] / 5.0).abs() < 1.0, "{tab:?} of {bar:?}");
    }
    let first = tabs.first().ok_or("no tab")?;
    let last = tabs.last().ok_or("no tab")?;
    let (left, right) = (first[0] - bar[0], bar[0] + bar[2] - last[0] - last[2]);
    assert!((left - right).abs() < 1.0, "off centre: {left} and {right}");
    Ok(())
}

/// Dies with `Allowed · waited 0:00` under each of the recorded turn's five allowed calls,
/// answered the moment they were asked; a person's twelve-second wait keeps its receipt.
#[test]
fn only_an_allowed_call_that_waited_on_its_answer_keeps_a_receipt() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let receipts: Vec<&str> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key.as_deref().filter(|key| key.ends_with(".receipt")))
        .collect();
    assert!(receipts.is_empty(), "{receipts:?}");
    drop(shown);
    // The recording answers its ask at once; a person took twelve seconds over it.
    let mut runtime = phone_in(recording("approval-allow")?, usize::MAX, PRO)?;
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let threads = hub.model.wire.threads.values_mut();
            let gates = threads.flat_map(|thread| thread.transcript.tools.values_mut());
            for gate in gates.filter_map(|call| call.gate.as_mut()) {
                let later = gate.asked.0.saturating_add(12_000);
                gate.answered = Some(yd_core::ids::Millis(later));
            }
        }
    });
    rest(&mut runtime);
    let shown = runtime.elements();
    let kept = ending(&shown, ".receipt").ok_or("the waited call lost its receipt")?;
    let said = row_text(&shown, kept.key.as_deref().unwrap_or_default())?;
    assert_eq!(said, "Allowed · waited 0:12");
    Ok(())
}

/// Dies with no bar under the session list: the bar is under every screen of the phone, and
/// on the list Chat is lit.
#[test]
fn the_bar_is_drawn_under_the_session_list_with_chat_lit() -> Check {
    let mut runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    runtime.update(|win, _| narrow::change(win, |one| one.screen = narrow::Screen::Threads));
    rest(&mut runtime);
    assert!(live(&runtime, "narrow.threads"), "the list is up");
    let shown = runtime.elements();
    let chat = by_key(&shown, "narrow.bar.chat").ok_or("no bar under the list")?;
    assert_eq!(chat.label.as_deref(), Some("Chat, shown"));
    Ok(())
}

/// The first words of `kernel-cells` and of `tools-turn`, which name their unnamed sessions:
/// a phone over the kernel's six cells, then a second session of two cells fed beside it.
const FIRST_SAID: (&str, &str) = (
    "Run the kernel cells, then reply done.",
    "Make exactly these tool calls, one at a time, in this order,…",
);

fn two_sessions() -> Result<(Runtime<Win>, ThreadId, ThreadId), Box<dyn Error>> {
    let (first, second) = (recording("kernel-cells")?, recording("tools-turn")?);
    let mut runtime = phone_in(first, usize::MAX, PRO)?;
    feed(&mut runtime, second, 0, usize::MAX);
    rest(&mut runtime);
    Ok((runtime, made(first)?, made(second)?))
}

/// The IPython pane's header: the session's title and its cells.
fn notebook(runtime: &Runtime<Win>) -> Result<String, Box<dyn Error>> {
    let shown = runtime.elements();
    let header = ending(&shown, ".pane-header").ok_or("no IPython header")?;
    let key = header.key.as_deref().ok_or("no key")?;
    row_text(&shown, key)
}

/// Dies with the first session's six cells under the second session's name: a session's panel
/// opened from the bar is the session's the person is in, both ways.
#[test]
fn a_sessions_panel_from_the_bar_is_the_session_shown() -> Check {
    let (mut runtime, first, second) = two_sessions()?;
    let ways = [
        (first.clone(), "6 cells", FIRST_SAID.0),
        (second, "2 cells", FIRST_SAID.1),
        (first, "6 cells", FIRST_SAID.0),
    ];
    for (thread, cells, named) in ways {
        runtime.update(move |win, _| {
            yd_ui::shown::show(win, thread.clone());
            narrow::opened(win);
        });
        rest(&mut runtime);
        if !bar(&runtime).contains(&"ipython".to_owned()) {
            tap(&mut runtime, "narrow.bar.all")?;
            tap(&mut runtime, "narrow.all.ipython")?;
        } else {
            tap(&mut runtime, "narrow.bar.ipython")?;
        }
        assert_eq!(filled(&runtime)?, Some(IPython));
        assert_eq!(title(&runtime)?, named);
        assert!(
            notebook(&runtime)?.ends_with(cells),
            "{named}: {}",
            notebook(&runtime)?
        );
    }
    Ok(())
}

/// Dies with no switch in the top row, then with the first session's cells after a switch:
/// the panel follows the session picked, and its back is still All, where it was opened.
#[test]
fn the_top_row_switches_session_and_the_panel_follows() -> Check {
    let (mut runtime, first, second) = two_sessions()?;
    runtime.update(move |win, _| yd_ui::shown::show(win, first.clone()));
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.ipython")?;
    assert!(notebook(&runtime)?.ends_with("6 cells"));
    tap(&mut runtime, "narrow.session")?;
    tap(
        &mut runtime,
        &format!("narrow.sessions.{}", second.as_str()),
    )?;
    assert!(!live(&runtime, "narrow.sessions"), "the list closes");
    assert_eq!(filled(&runtime)?, Some(IPython), "the panel stays");
    assert_eq!(title(&runtime)?, FIRST_SAID.1);
    assert!(notebook(&runtime)?.ends_with("2 cells"));
    tap(&mut runtime, "narrow.back")?;
    assert!(
        live(&runtime, "narrow.all"),
        "back is All, where the panel was opened"
    );
    assert_eq!(title(&runtime)?, FIRST_SAID.1, "in the session switched to");
    Ok(())
}

/// Dies with Settings under the session's name with a switch: a panel about the app shows
/// the same in every session, so its top row names it and offers no session.
#[test]
fn a_panel_about_the_app_names_itself_and_ignores_the_session() -> Check {
    let (mut runtime, first, second) = two_sessions()?;
    runtime.update(move |win, _| yd_ui::shown::show(win, first.clone()));
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    assert_eq!(filled(&runtime)?, Some(PaneKind::Settings));
    assert_eq!(title(&runtime)?, "Settings");
    assert!(!live(&runtime, "narrow.session"), "no switch");
    runtime.update(move |win, _| yd_ui::shown::show(win, second.clone()));
    rest(&mut runtime);
    assert_eq!(filled(&runtime)?, Some(PaneKind::Settings));
    assert_eq!(title(&runtime)?, "Settings");
    Ok(())
}

/// Dies with Settings' groups, settings and text squeezed side by side in a phone's width, or
/// Appearance lit before any was picked: on a phone the groups are a list a group opens from.
#[test]
fn settings_on_a_phone_is_a_list_of_groups_that_each_open() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    let shown = runtime.elements();
    let groups = ending(&shown, ".groups").ok_or("no groups")?;
    let key = groups.key.clone().unwrap_or_default();
    let pane = key.trim_end_matches(".groups").to_owned();
    let wide = by_key(&shown, &pane).ok_or("no pane")?.rect[2];
    assert!(
        groups.rect[2] >= wide - 1.0,
        "groups {:?} in {wide}",
        groups.rect
    );
    assert!(ending(&shown, ".text-column").is_none(), "no text column");
    let lit = shown.iter().filter(|e| {
        let row = e
            .key
            .as_deref()
            .is_some_and(|k| k.contains(".group.") && !k.ends_with(".icon"));
        row && e.fill.a > 0.0
    });
    let lit: Vec<_> = lit.filter_map(|e| e.key.clone()).collect();
    assert!(lit.is_empty(), "no group is picked yet: {lit:?}");
    tap(&mut runtime, &format!("{pane}.group.Chat"))?;
    let shown = runtime.elements();
    assert!(
        ending(&shown, ".groups").is_none(),
        "the list gives way to the group"
    );
    let rows = ending(&shown, ".rows").ok_or("no settings")?;
    assert!(
        rows.rect[2] >= wide - 1.0,
        "settings {:?} in {wide}",
        rows.rect
    );
    tap(&mut runtime, "narrow.back")?;
    assert!(
        ending(&runtime.elements(), ".groups").is_some(),
        "back is the list"
    );
    Ok(())
}

/// Dies with Changes or Code saying the Mac app is needed on a phone whose host sends them, a
/// panel only the Mac app fills not saying so, or a section heading back over the grid.
#[test]
fn all_says_only_of_what_the_host_does_not_serve_that_it_needs_the_mac_app() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            hub.model.wire.served = Some(vec![Files, Code, Changes]);
        }
    });
    tap(&mut runtime, "narrow.bar.all")?;
    let shown = runtime.elements();
    let said = |slug: &str| {
        let key = format!("narrow.all.{slug}");
        by_key(&shown, &key)
            .and_then(|e| e.label.clone())
            .unwrap_or_default()
    };
    let mac = yd_panes::compact::MAC_APP;
    for slug in ["changes", "code"] {
        assert!(!said(slug).contains(mac), "{slug}: {}", said(slug));
    }
    assert!(said("hosts").contains(mac), "hosts: {}", said("hosts"));
    let texts: Vec<&str> = shown.iter().filter_map(|e| e.text.as_deref()).collect();
    for heading in yd_panes::has::LACKS {
        assert!(!texts.contains(&heading), "a heading: {heading}");
    }
    Ok(())
}

/// Dies with a news dot on Changes reading "0 files": a feed that failed brings its pane, but a
/// failure with nothing in it is no news, and its tile says it is not available.
#[test]
fn a_panel_with_nothing_in_it_carries_no_news_dot() -> Check {
    use yd_core::feed::{CHANGES, FeedEvent, FeedStatus};
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            hub.model.wire.served = Some(vec![Changes]);
        }
        let failed = FeedStatus::Error(yd_ui::states::status::UNSENT.to_owned());
        let failed = yd_core::msg::Msg::Feed(CHANGES, FeedEvent::Status(failed));
        yd_ui::win::dispatch(win, failed);
    });
    rest(&mut runtime);
    tap(&mut runtime, "narrow.bar.all")?;
    assert!(
        live(&runtime, "narrow.all.changes"),
        "Changes says why it is empty"
    );
    assert!(!live(&runtime, "narrow.all.changes.dot"), "and is no news");
    let shown = runtime.elements();
    let tile = by_key(&shown, "narrow.all.changes").ok_or("no tile")?;
    assert_eq!(
        tile.label.as_deref(),
        Some("Changes, not available"),
        "not 0 files"
    );
    Ok(())
}

/// Dies with a phone's Settings a bare column of names whose rows carry the Mac's scope switch and
/// keys: each group has an icon and a line of what it holds, and opens under its own title.
#[test]
fn a_phones_settings_list_says_what_each_group_holds() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    let shown = runtime.elements();
    let groups = ending(&shown, ".groups").ok_or("no groups")?;
    let pane = groups.key.clone().unwrap_or_default();
    let pane = pane.trim_end_matches(".groups").to_owned();
    let row = format!("{pane}.group.Appearance");
    let inside = |end: &str| by_key(&shown, &format!("{row}.{end}")).is_some();
    assert!(inside("icon"), "Appearance has its icon");
    let says: Vec<&str> = shown
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.ends_with(".says")))
        .filter_map(|e| e.text.as_deref())
        .collect();
    // Incident: "Off", "None" and "When there is room" stood beside names with no word of what
    // they were the value of.
    assert_eq!(says, ["Yi Dark"], "the theme in use, and nothing unclear");
    let says = "Yi Dark";
    let label = by_key(&shown, &row).and_then(|e| e.label.clone());
    assert_eq!(
        label.as_deref(),
        Some(format!("Appearance, {says}").as_str())
    );
    tap(&mut runtime, &row)?;
    let shown = runtime.elements();
    let title = by_key(&shown, &format!("{pane}.title")).and_then(|e| e.text.clone());
    assert_eq!(title.as_deref(), Some("Appearance"), "the group's title");
    assert!(
        by_key(&shown, &format!("{pane}.scope")).is_none(),
        "no scope switch"
    );
    let keys = shown.iter().filter_map(|e| e.text.as_deref());
    let keys: Vec<&str> = keys.filter(|t| t.starts_with("appearance.")).collect();
    assert_eq!(keys, Vec::<&str>::new(), "no setting keys");
    Ok(())
}

/// Dies with bright tiles under every settings row, a group saying "on · on" or a model's raw id,
/// or the footer over the last group: the cards are quiet and say what a person reads.
#[test]
fn a_phones_settings_cards_are_quiet_and_say_what_a_person_reads() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    let shown = runtime.elements();
    let cards = shown
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.contains(".cards.")));
    let loud: Vec<_> = cards
        .filter(|e| e.fill.a > 0.08)
        .filter_map(|e| e.key.clone())
        .collect();
    assert_eq!(loud, Vec::<String>::new(), "a card brighter than a step");
    let tiles = shown
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.ends_with(".icon")));
    let lit: Vec<_> = tiles
        .filter(|e| e.fill.a > 0.0)
        .filter_map(|e| e.key.clone())
        .collect();
    assert_eq!(lit, Vec::<String>::new(), "an icon on a tile");
    let says: Vec<String> = shown
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.ends_with(".says")))
        .filter_map(|e| e.text.clone())
        .collect();
    let cryptic: Vec<&String> = says
        .iter()
        .filter(|s| s.contains("on ·") || s.contains("off ·") || s.contains('/'))
        .collect();
    assert_eq!(
        cryptic,
        Vec::<&String>::new(),
        "lines a person cannot read: {says:?}"
    );
    assert!(
        !live(&runtime, "settings-9.footer"),
        "no footer over the list"
    );
    Ok(())
}

/// Dies with Trace, Settings and Themes drawn as one sliders glyph side by side in All, where a
/// finger finds a panel by its picture before its name.
#[test]
fn trace_settings_and_themes_each_have_their_own_glyph() {
    let names = [Trace, PaneKind::Settings, PaneKind::Themes]
        .map(|kind| yd_ui::chrome::tabs::icon_of(kind).name);
    assert!(
        names[0] != names[1] && names[1] != names[2] && names[0] != names[2],
        "{names:?}"
    );
}

/// Dies with the code 66 points in, past a 38-point `In` column, then with the digest on two
/// lines, past the edge: a cell's prompt sits over its code, and a long word breaks inside.
#[test]
fn a_cells_long_words_wrap_inside_a_phones_width() -> Check {
    let cells = super::super::scenes::kernel_read();
    let mut runtime = phone_in(&cells, usize::MAX, PRO)?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.ipython")?;
    let shown = runtime.elements();
    let drawn = |word: &str| {
        let line = shown.iter().filter(|e| !e.exiting);
        let mut line = line.into_iter();
        let found = line.find(|e| e.text.as_deref().is_some_and(|t| t.starts_with(word)));
        found.map(|e| e.rect).ok_or(format!("no {word} drawn"))
    };
    let one = drawn("import sys")?[3];
    let [x, _, w, h] = drawn("digest = ")?;
    let edge = ending(&shown, "narrow.bar").ok_or("no bar")?.rect[2];
    assert!(
        x < 40.0 && x + w <= edge,
        "{x}, {w}: the code is indented past its prompt"
    );
    // The 64 hex digits are wider than the line: under `digest =` they take two lines.
    assert!(
        h >= 3.0 * one - 0.5,
        "{h} for lines of {one}: the digest runs off the edge"
    );
    Ok(())
}

/// Where the window is: its screen, the kind that fills it, and the session it shows.
type Place = (narrow::Screen, Option<PaneKind>, Option<ThreadId>);

fn at(runtime: &Runtime<Win>) -> Result<Place, Box<dyn Error>> {
    let hub = runtime.state.hub.try_borrow()?;
    let screen = narrow::of(&hub, root::MAIN).ok_or("not narrow")?.screen;
    let fresh = yd_ui::shown::fresh(&hub, root::MAIN);
    let thread = yd_ui::shown::thread(&hub, root::MAIN).filter(|_| !fresh);
    let grid = &hub.model.grid;
    let kind = grid.fills(root::MAIN).and_then(|pane| grid.kind(pane));
    Ok((screen, kind, thread.map(|thread| thread.id.clone())))
}

/// Dies at the first screen whose back is not its fixed parent, as on an iPhone: chat to list,
/// panel to All, group to Settings; the list, All and bar tabs have none; the list keeps its place.
#[test]
fn back_is_each_screens_parent_and_the_list_keeps_its_place() -> Check {
    use narrow::Screen::{All, Pane, Threads};
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for n in 0..60u64 {
                let id = ThreadId::new(format!("many-{n:04}"));
                let mut thread = yd_core::reduce::threads::Thread::new(id);
                thread.cwd = "/srv/many".to_owned();
                thread.title = Some(format!("Thread {n}"));
                thread.last_activity = yd_core::ids::Millis(1_000_000_u64.saturating_sub(n * 1000));
                hub.model.wire.threads.insert(thread.id.clone(), thread);
            }
        }
    });
    rest(&mut runtime);
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(at(&runtime)?.0, Threads, "a chat's back is the list");
    assert!(!live(&runtime, "narrow.back"), "the list has no back");
    let (x, y) = centre(&runtime, "shell.sidebar.scroll")?;
    runtime.wheel_xy(x, y, 0.0, -900.0);
    rest(&mut runtime);
    let row = "shell.thread.many-0030.sidebar-row";
    let top = |runtime: &Runtime<Win>| {
        let shown = runtime.elements();
        by_key(&shown, row).map(|e| e.rect[1])
    };
    let scrolled = top(&runtime).ok_or("the row is not near the view")?;
    tap(&mut runtime, row)?;
    let session = (Pane, Some(Chat), Some(ThreadId::new("many-0030")));
    assert_eq!(at(&runtime)?, session);

    // Tabs are not moves: the chat's back is still the list after them.
    tap(&mut runtime, "narrow.bar.all")?;
    assert_eq!(at(&runtime)?.0, All);
    assert!(!live(&runtime, "narrow.back"), "All has no back");
    tap(&mut runtime, "narrow.all.trace")?;
    assert_eq!(at(&runtime)?.1, Some(Trace));
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(
        at(&runtime)?.0,
        All,
        "a panel opened from All goes back to All"
    );
    tap(&mut runtime, "narrow.bar.changes")?;
    assert_eq!(at(&runtime)?.1, Some(Changes));
    assert!(!live(&runtime, "narrow.back"), "a bar tab has no back");
    swipe(&mut runtime, 2.0, 160.0);
    assert_eq!(at(&runtime)?.1, Some(Changes), "nor does a swipe move it");
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    let shown = runtime.elements();
    let groups = shown
        .iter()
        .find(|e| e.key.as_deref().is_some_and(|k| k.ends_with(".groups")));
    let pane = groups.and_then(|e| e.key.clone()).ok_or("no groups")?;
    let pane = pane.trim_end_matches(".groups").to_owned();
    tap(&mut runtime, &format!("{pane}.group.Chat"))?;
    tap(&mut runtime, "narrow.back")?;
    assert!(
        live(&runtime, &format!("{pane}.groups")),
        "a group's back is its list"
    );
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(
        at(&runtime)?.0,
        All,
        "Settings opened from All goes back to All"
    );
    tap(&mut runtime, "narrow.bar.chat")?;
    assert_eq!(at(&runtime)?, session);
    swipe(&mut runtime, 2.0, 160.0);
    assert_eq!(
        at(&runtime)?.0,
        Threads,
        "a swipe does what the chat's back does"
    );
    let again = top(&runtime).ok_or("the list is not where it was")?;
    assert!(
        (again - scrolled).abs() < 1.0,
        "row at {again}, was at {scrolled}"
    );
    Ok(())
}

/// Dies with a pinned row's mark a 16-point target on a phone, where a finger needs 44 to unpin
/// it without opening the chat under it.
#[test]
fn a_pinned_rows_mark_is_a_fingers_size_on_a_phone() -> Check {
    let recorded = include_str!("../../../../../../fixtures/wire/turn.jsonl");
    let mut runtime = phone(recorded)?;
    let thread = made(recorded)?;
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let pinned = hub.model.wire.threads.get_mut(&thread).ok_or("no thread")?;
        pinned.pinned = Some(yd_core::ids::Millis(1_794_679_000_000));
    }
    tap(&mut runtime, "narrow.back")?;
    let key = ["shell.pin.pinned.", thread.as_str()].concat();
    let shown = runtime.elements();
    let mark = by_key(&shown, &key).ok_or("the pinned row has no mark")?;
    // The narrow view is zoomed: its points on the glass are its own times the zoom.
    let k = runtime.zoom();
    let [_, _, wide, high] = mark.rect.map(|side| side * k);
    assert!(wide >= 43.5 && high >= 43.5, "a {wide}x{high} target");
    Ok(())
}
/// Dies with the changed-settings view, or a search, whose back is not the list of groups.
#[test]
fn every_view_under_the_settings_list_goes_back_to_it() -> Check {
    use yd_panes::settings::pane::state::{State, Tab};
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    let pane = {
        let hub = runtime.state.hub.try_borrow()?;
        hub.model.grid.fills(root::MAIN).ok_or("no pane")?
    };
    type Open = fn(&mut State);
    let under: [(&str, Open); 3] = [
        ("a group", |s| s.group = Some("Chat".to_owned())),
        ("the changed settings", |s| s.tab = Tab::Changed),
        ("a search", |s| s.search = "theme".to_owned()),
    ];
    for (view, open) in under {
        runtime.update(move |win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut()
                && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
            {
                open(state);
            }
        });
        rest(&mut runtime);
        let groups = |runtime: &Runtime<Win>| ending(&runtime.elements(), ".groups").is_some();
        assert!(!groups(&runtime), "{view} is not over the list");
        tap(&mut runtime, "narrow.back")?;
        assert!(groups(&runtime), "{view}'s back is not the list");
    }
    Ok(())
}

/// The Terminal pane this phone fills and the feed of the shell it shows.
fn shown_shell(
    runtime: &Runtime<Win>,
) -> Result<(yd_core::ids::PaneId, yd_core::ids::FeedId), Box<dyn Error>> {
    let hub = runtime.state.hub.try_borrow()?;
    let pane = hub
        .model
        .grid
        .fills(root::MAIN)
        .ok_or("nothing fills the window")?;
    let shells = hub
        .panes
        .get::<yd_ui::term::view::state::Shells>(Some(pane));
    match shells.map(|shells| shells.active) {
        Some(yd_ui::term::view::state::Tab::Shell(feed)) => Ok((pane, feed)),
        _ => Err("no shell is shown".into()),
    }
}

/// Dies with Terminal reopened on a shell that could not start, waiting for a press of "Start a
/// new shell", or with a live shell left for a second one: opening the tab lands on a live shell.
#[test]
fn opening_terminal_replaces_a_dead_shell_and_keeps_a_live_one() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.terminal")?;
    let (pane, first) = shown_shell(&runtime)?;
    let say = |runtime: &mut Runtime<Win>, status: yd_core::feed::FeedStatus| {
        runtime.update(move |win, _| {
            yd_ui::win::dispatch(
                win,
                yd_core::msg::Msg::Feed(first, yd_core::feed::FeedEvent::Status(status.clone())),
            )
        });
        rest(runtime);
    };
    say(&mut runtime, yd_core::feed::FeedStatus::Live);
    tap(&mut runtime, "narrow.bar.chat")?;
    tap(&mut runtime, "narrow.bar.terminal")?;
    assert_eq!(
        shown_shell(&runtime)?,
        (pane, first),
        "a live shell is attached to again"
    );
    say(
        &mut runtime,
        yd_core::feed::FeedStatus::Error("the shell could not start".to_owned()),
    );
    tap(&mut runtime, "narrow.bar.chat")?;
    tap(&mut runtime, "narrow.bar.terminal")?;
    let (again, fresh) = shown_shell(&runtime)?;
    assert_eq!(again, pane, "the same pane");
    assert_ne!(fresh, first, "a new shell starts with no press");
    let hub = runtime.state.hub.try_borrow()?;
    let shells = hub
        .panes
        .get::<yd_ui::term::view::state::Shells>(Some(pane))
        .ok_or("no shells")?;
    assert!(shells.shell(first).is_none(), "the dead one is hung up");
    Ok(())
}

/// Holds a finger on `key` as long as a person does for a menu, then lifts it.
fn long_press(runtime: &mut Runtime<Win>, key: &str) -> Check {
    let shown = runtime.elements();
    let [x, y, w, h] = by_key(&shown, key).ok_or_else(|| format!("no {key}"))?.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    // Incident: a wall-clock hold drew too few frames on a loaded machine, and Rune times a hold
    // by its frame clock, so the press lifted as a tap (#3011). 48 frames are 0.8 s.
    for _ in 0..48 {
        runtime.frame(1.0 / 60.0);
    }
    runtime.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    rest(runtime);
    Ok(())
}

/// Dies with a held finger on a Files row taken as a tap that opens the folder, and no menu: the
/// row's drag to attach took the hold that a phone's right-click is.
#[test]
fn a_long_press_on_a_files_row_opens_its_menu_and_not_the_folder() -> Check {
    use yd_core::feed::{FILES, FeedEvent};
    use yd_core::row::Row;
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    let mut child = Row::new("src/a.rs")
        .text("kind", "file")
        .text("name", "a.rs");
    child.parent = Some(yd_core::ids::RowId::new("src"));
    let rows = vec![
        Row::new("src").text("kind", "dir").text("name", "src"),
        child,
    ];
    runtime.update(move |win, _| {
        yd_ui::win::dispatch(
            win,
            yd_core::msg::Msg::Feed(FILES, FeedEvent::Reset(rows.clone())),
        );
    });
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.files")?;
    let shown = runtime.elements();
    let row = shown
        .iter()
        .filter_map(|e| e.key.clone())
        .find(|k| k.ends_with(".row.src"));
    let row = row.ok_or("no src row")?;
    long_press(&mut runtime, &row)?;
    assert!(
        live(&runtime, yd_ui::menu::context::KEY),
        "the hold opens the row's menu"
    );
    let opened = runtime
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .any(|k| k.ends_with(".row.src/a.rs"));
    assert!(!opened, "the hold is not a tap as well");
    Ok(())
}

/// Dies with a held finger on a shell opening nothing: the screen's drag for selecting text took
/// the hold that a phone's right-click is, so the Mac's shell menu never came.
#[test]
fn a_long_press_on_a_shell_opens_its_menu() -> Check {
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.terminal")?;
    let (pane, feed) = shown_shell(&runtime)?;
    long_press(&mut runtime, &yd_ui::term::view::screen_key(pane, feed))?;
    assert!(
        live(&runtime, yd_ui::menu::context::KEY),
        "the hold opens the shell's menu"
    );
    Ok(())
}

/// A thread list naming two sessions, one that ended unseen and one read, as a server answers it.
const LISTED: [&str; 2] = [
    r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":901,"method":"session/list","params":{}}}"#,
    r#"{"dir":"recv","frame":{"jsonrpc":"2.0","id":901,"result":{"sessions":[{"sessionId":"news","cwd":"/work/tally","title":"Count the files","_meta":{"yi":{"unseen":2,"lastState":"idle","lastEventMs":1794679000000,"pinnedMs":null}}},{"sessionId":"read","cwd":"/work/atlas","title":"Tidy the cache","_meta":{"yi":{"unseen":0,"lastState":"idle","lastEventMs":1794678000000,"pinnedMs":null}}}]}}}"#,
];

/// Dies with a ring beside every idle session, a finished one saying nothing under its title, or
/// its dot still there once it was opened.
#[test]
fn a_row_says_why_it_is_not_idle_and_opening_it_clears_its_dot() -> Check {
    let mut runtime = phone(recording("turn")?)?;
    feed(&mut runtime, &LISTED.join("\n"), 0, usize::MAX);
    tap(&mut runtime, "narrow.back")?;
    let under = |runtime: &Runtime<Win>, id: &str| {
        let key = format!("shell.under.thread.{id}");
        by_key(&runtime.elements(), &key).and_then(|e| e.text.clone())
    };
    assert_eq!(under(&runtime, "news").as_deref(), Some("Finished"));
    assert!(live(&runtime, "shell.dot.thread.news"), "news has its dot");
    assert_eq!(under(&runtime, "read"), None, "idle has one line");
    assert!(!live(&runtime, "shell.dot.thread.read"), "and no mark");
    tap(&mut runtime, "shell.thread.news.sidebar-row")?;
    tap(&mut runtime, "narrow.back")?;
    assert!(!live(&runtime, "shell.dot.thread.news"), "opened: no dot");
    assert_eq!(under(&runtime, "news"), None);
    Ok(())
}

/// Dies with a session that waits or runs saying nothing of it under its title.
#[test]
fn a_waiting_row_says_what_it_asks_and_a_running_one_that_it_works() -> Check {
    let mut runtime = unframed_at("shell/narrow", SIZE)?;
    rest(&mut runtime);
    tap(&mut runtime, "narrow.back")?;
    let shown = runtime.elements();
    let under = |id: &str| {
        let key = format!("shell.under.thread.{id}");
        by_key(&shown, &key).and_then(|e| e.text.clone())
    };
    // Incident: it gave the ask's terms, "sandbox on · no network", and not what was asked.
    let waits = "Waiting for you · cargo test -p api upload::";
    assert_eq!(under("rate-limit-uploads").as_deref(), Some(waits));
    assert_eq!(
        under("migrate-sessions-to-uuids").as_deref(),
        Some("Working")
    );
    assert_eq!(
        under("tidy-ci-cache-keys"),
        None,
        "an idle row has one line"
    );
    Ok(())
}

/// Dies with a search that misses a session its fold hides, matches on no project, or leaves the
/// message box under the keyboard's results; closing it gives the whole list back.
#[test]
fn the_list_is_searched_by_title_and_project_folds_ignored() -> Check {
    let mut runtime = phone(recording("turn")?)?;
    feed(&mut runtime, &LISTED.join("\n"), 0, usize::MAX);
    tap(&mut runtime, "narrow.back")?;
    tap(&mut runtime, "shell.group.tally.sidebar-label")?;
    let rows = |runtime: &Runtime<Win>| -> Vec<String> {
        let shown = runtime.elements();
        let keys = shown.iter().filter(|e| !e.exiting).filter_map(|e| {
            let id = e.key.as_deref()?.strip_prefix("shell.thread.")?;
            Some(id.strip_suffix(".sidebar-row")?.to_owned())
        });
        keys.collect()
    };
    assert!(!rows(&runtime).contains(&"news".to_owned()), "folded away");
    let search = |runtime: &mut Runtime<Win>, words: &str| -> Check {
        tap(runtime, "narrow.find")?;
        runtime.key(rune::KeyEvent::from(rune::Key::Text(words.to_owned())));
        rest(runtime);
        Ok(())
    };
    search(&mut runtime, "COUNT")?;
    assert_eq!(rows(&runtime), ["news"], "by its title");
    assert!(!live(&runtime, "new-chat.composer"), "the box makes room");
    tap(&mut runtime, "narrow.find")?;
    assert!(
        live(&runtime, "new-chat.composer"),
        "closed: the box is back"
    );
    search(&mut runtime, "atlas tidy")?;
    assert_eq!(rows(&runtime), ["read"], "by its project and title");
    tap(&mut runtime, "narrow.find")?;
    search(&mut runtime, "zzz")?;
    assert!(live(&runtime, "shell.none"), "nothing found is said");
    Ok(())
}
