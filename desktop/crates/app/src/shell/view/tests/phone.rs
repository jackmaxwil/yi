//! A phone's window, 390 by 844: one pane at a time, a bar that keeps the two panels used
//! last, and All, which says of each recorded session the panels its own lines call for.

use yd_core::ids::AgentId;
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
    phone_at(recording, to, SIZE)
}

/// [`phone_to`] in a window of `size`.
fn phone_at(recording: &str, to: usize, size: (f32, f32)) -> Result<Runtime<Win>, Box<dyn Error>> {
    let win = root::init();
    {
        let mut hub = win.hub.try_borrow_mut()?;
        play(&mut hub.model, &lines(recording, 0, to))?;
        if let Ok(thread) = made(recording) {
            yd_ui::shown::pick(&mut hub, root::MAIN, thread);
        }
        root::blank(&mut hub, root::MAIN);
        hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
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

/// What a recording calls for is read off its own lines: a child's update, a picture, a `bash`
/// call. Dies with no Terminal tile for `approval-allow` when All lists only the grid's panes.
#[test]
fn each_recording_ends_on_a_phone_with_the_panels_its_own_lines_call_for() -> Check {
    for (name, recording) in RECORDED {
        let child = recording.contains("\"_yi/subagent_update\"");
        let picture = recording.contains("\"type\":\"image\"");
        let mut runtime = phone(recording)?;
        assert_eq!(filled(&runtime)?, Some(Chat), "{name}: the chat fills it");
        assert_eq!(bar(&runtime), ["chat", "all"], "{name}: a new bar");
        tap(&mut runtime, "narrow.bar.all")?;
        let tiles = tiles(&runtime);
        assert!(tiles.contains(&Chat), "{name}: {tiles:?}");
        assert_eq!(tiles.contains(&Agents), child, "{name}: a child agent");
        assert_eq!(tiles.contains(&IPython), picture, "{name}: a picture");
        // A command the agent ran is on the wire with what it printed: the terminal shows that.
        let ran = recording.contains("\"toolName\":\"bash\"");
        assert_eq!(tiles.contains(&Terminal), ran, "{name}: a command run");
        let fed = |kind: &&PaneKind| yd_panes::has::lacks(**kind).is_some() && **kind != Terminal;
        assert_eq!(tiles.iter().find(fed), None, "{name}: a tile no host feeds");
    }
    Ok(())
}

/// Dies with no pane filling once Code's tile is pressed when nothing fills the window again
/// after a pane opens, and on every other frame when `Fill` is said of the pane that fills.
#[test]
fn a_tile_fills_the_window_and_takes_the_bar_slot_used_longest_ago() -> Check {
    let mut runtime = unframed_at("shell/narrow-all-fed", SIZE)?;
    rest(&mut runtime);
    assert_eq!(bar(&runtime), ["chat", "changes", "files", "all"]);
    tap(&mut runtime, "narrow.all.code")?;
    assert_eq!(filled(&runtime)?, Some(Code));
    assert_eq!(bar(&runtime), ["chat", "code", "files", "all"], "in place");
    tap(&mut runtime, "narrow.bar.files")?;
    assert_eq!(filled(&runtime)?, Some(Files));
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.changes")?;
    assert_eq!(bar(&runtime), ["chat", "changes", "files", "all"]);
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
    assert_eq!(
        bar(&runtime),
        ["chat", "all"],
        "a conversation takes no slot"
    );
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(title(&runtime)?, own, "back is the parent's chat");
    assert!(live(&runtime, "narrow.bar"), "not the thread list");
    Ok(())
}

/// Dies with the first session's Agents in the second's bar when one bar serves every session.
#[test]
fn the_bar_is_kept_a_session_and_a_thread_picked_opens_on_its_chat() -> Check {
    let mut runtime = unframed_at("shell/narrow-all", SIZE)?;
    rest(&mut runtime);
    assert_eq!(bar(&runtime), ["chat", "agents", "trace", "all"]);
    let own = title(&runtime)?;
    tap(&mut runtime, "narrow.back")?;
    assert!(!live(&runtime, "narrow.bar"), "the list has no bar");
    let other = "shell.thread.tidy-ci-cache-keys.sidebar-row";
    tap(&mut runtime, other)?;
    assert_eq!(title(&runtime)?, "Tidy CI cache keys");
    assert_eq!(filled(&runtime)?, Some(Chat));
    assert_eq!(bar(&runtime), ["chat", "all"], "another session's bar");
    tap(&mut runtime, "narrow.back")?;
    let rows = runtime.elements();
    let back = rows
        .iter()
        .find(|e| e.text.as_deref() == Some(own.as_str()));
    let [x, y, w, h] = back.ok_or("the first session's row")?.rect;
    drop(rows);
    let at = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(at.0, at.1);
    runtime.pointer_down(at.0, at.1);
    runtime.pointer_up(at.0, at.1);
    rest(&mut runtime);
    assert_eq!(title(&runtime)?, own);
    assert_eq!(bar(&runtime), ["chat", "agents", "trace", "all"], "kept");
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

/// Dies with All still drawn after a swipe in from the left edge when no edge hears a finger.
#[test]
fn a_swipe_in_from_an_edge_goes_to_the_bars_next_panel_and_past_chat_to_the_list() -> Check {
    let mut runtime = unframed_at("shell/narrow-all-fed", SIZE)?;
    rest(&mut runtime);
    assert!(live(&runtime, "narrow.all"), "it starts on All");
    swipe(&mut runtime, 2.0, 160.0);
    assert!(!live(&runtime, "narrow.all"));
    assert_eq!(filled(&runtime)?, Some(Files), "the panel before All");
    // A finger is in the view's points, as an element's rectangle is.
    let wide = SIZE.0 / runtime.zoom();
    swipe(&mut runtime, wide - 2.0, wide - 160.0);
    assert!(live(&runtime, "narrow.all"), "and on again to All");
    swipe(&mut runtime, 100.0, 260.0);
    assert!(
        live(&runtime, "narrow.all"),
        "a swipe from the middle is no edge's"
    );
    for _ in 0..3 {
        swipe(&mut runtime, 2.0, 160.0);
    }
    assert_eq!(filled(&runtime)?, Some(Chat));
    assert!(live(&runtime, "narrow.bar"));
    swipe(&mut runtime, 2.0, 160.0);
    assert!(
        !live(&runtime, "narrow.bar"),
        "past Chat is the thread list"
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
    assert_eq!(bar(&runtime), ["chat", "trace", "all"]);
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
    tap(&mut runtime, "narrow.bar.trace")?;
    assert_eq!(dots(&runtime), [""; 0], "and stays seen behind");
    Ok(())
}

/// Dies with "Back to the chat" on a file's code pane when any pane about a thing is taken for
/// a child's conversation, and with another pane filling when the bar opens an empty viewer.
#[test]
fn a_code_pane_about_a_file_is_a_panel_and_its_bar_button_goes_back_to_it() -> Check {
    use yd_core::address::uri::Address;
    use yd_core::kind::Kind;
    let mut runtime = unframed_at("shell/narrow-approval", SIZE)?;
    rest(&mut runtime);
    let file = Address::new(Kind::File, "src/main.rs")?;
    runtime.update(move |win, tx| yd_ui::grid_view::beside::show(win, tx, &file, None, false));
    rest(&mut runtime);
    assert_eq!(filled(&runtime)?, Some(Code));
    let about = filling(&runtime)?;
    let shown = runtime.elements();
    let back = by_key(&shown, "narrow.back").ok_or("no back")?;
    assert_eq!(back.label.as_deref(), Some("All sessions"));
    drop(shown);
    assert_eq!(bar(&runtime), ["chat", "code", "all"]);
    tap(&mut runtime, "narrow.bar.chat")?;
    assert_eq!(filled(&runtime)?, Some(Chat));
    tap(&mut runtime, "narrow.bar.code")?;
    assert_eq!(
        filling(&runtime)?,
        about,
        "the pane about the file, not a new one"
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
/// result, the verb and the result columns sized for a Mac: the command takes the row first.
#[test]
fn a_phones_tool_row_gives_the_command_its_room_before_the_result() -> Check {
    let runtime = phone_at(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let row = ending(&shown, ".step.t1").ok_or("no row for the git command")?;
    let command = ending(&shown, ".step.t1.target").ok_or("no command")?;
    let room = row.rect[0] + row.rect[2] - command.rect[0];
    assert!(
        command.rect[2] >= room - 14.0,
        "the command has {:?} of the {room} after the icon",
        command.rect
    );
    // The short command fits, so its result keeps its room beside it.
    let short = ending(&shown, ".step.t8.target").ok_or("no git diff row")?;
    let result = row_text(&shown, &row_key(&shown, ".step.t8")?)?;
    assert_eq!(short.text.as_deref(), Some("git diff"));
    assert!(
        result.contains("git diff") && result.len() > "git diff".len(),
        "{result:?}"
    );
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
    let runtime = phone_at(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    for (step, said) in [
        ("t1", "Open Ran"),
        ("t2", "Open Read"),
        ("t7", "Open Edited"),
    ] {
        let row = ending(&shown, &format!(".step.{step}")).ok_or("no row")?;
        assert_eq!(row.label.as_deref(), Some(said));
        let verb = ending(&shown, &format!(".step.{step}.verb"));
        assert!(verb.is_none(), "{step} draws {:?}", verb.map(|v| &v.text));
    }
    let named = ending(&shown, ".step.t4.verb").ok_or("ipython lost its name")?;
    assert_eq!(named.text.as_deref(), Some("ipython"));
    Ok(())
}

/// Dies with the child named "Sleeper", its host name in sentence case: a phone's row has no
/// Now column, so the name is what the child was given to run.
#[test]
fn a_phones_child_row_says_what_the_child_ran() -> Check {
    let runtime = phone_at(recording("child-turn")?, usize::MAX, PRO)?;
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
    let mut runtime = phone_at(&cut, usize::MAX, PRO)?;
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
    let runtime = phone_at(recording("child-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let state = ending(&shown, ".spawned.no-such-child.state").ok_or("no row")?;
    assert_eq!(state.text.as_deref(), Some("Ended"));
    assert!(ending(&shown, ".spawned.no-such-child.stop").is_none());
    Ok(())
}

/// Dies with Chat at the left quarter and All at the right, two empty slots between: the bar
/// shares its width among the buttons it has, as an iOS tab bar does.
#[test]
fn the_bar_spreads_its_buttons_evenly_across_a_phone() -> Check {
    let runtime = phone_at(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let bar = ending(&shown, "narrow.bar").ok_or("no bar")?.rect;
    let tabs: Vec<[f32; 4]> = shown
        .iter()
        .filter(|e| !e.exiting && e.role == "tab")
        .map(|e| e.rect)
        .collect();
    assert_eq!(tabs.len(), 2, "Chat and All");
    for tab in &tabs {
        assert!((tab[2] - bar[2] / 2.0).abs() < 1.0, "{tab:?} of {bar:?}");
    }
    Ok(())
}

/// Dies with `Allowed · waited 0:00` under each of the recorded turn's five allowed calls,
/// answered the moment they were asked; a person's twelve-second wait keeps its receipt.
#[test]
fn only_an_allowed_call_that_waited_on_its_answer_keeps_a_receipt() -> Check {
    let runtime = phone_at(recording("tools-turn")?, usize::MAX, PRO)?;
    let shown = runtime.elements();
    let receipts: Vec<&str> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key.as_deref().filter(|key| key.ends_with(".receipt")))
        .collect();
    assert!(receipts.is_empty(), "{receipts:?}");
    drop(shown);
    // The recording answers its ask at once; a person took twelve seconds over it.
    let mut runtime = phone_at(recording("approval-allow")?, usize::MAX, PRO)?;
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
