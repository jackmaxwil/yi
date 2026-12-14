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
    phone_kept(recording, to, size, None)
}

/// [`phone_in`] whose settings file is in `kept`, as the phone app keeps its own.
fn phone_kept(
    recording: &str,
    to: usize,
    size: (f32, f32),
    kept: Option<&std::path::Path>,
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
        yd_core::settings::store::bar::declare_bar(&mut hub.model.settings.rows);
        if let Some(folder) = kept {
            use yd_panes::settings::pane::file::{Disk, restore};
            restore(&mut hub, Disk::in_folder(folder));
        }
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

/// What a recording calls for is read off its own lines: a child's update, a picture, a `bash`
/// call. Dies with no Terminal tile for `approval-allow` when All lists only the grid's panes.
#[test]
fn each_recording_ends_on_a_phone_with_the_panels_its_own_lines_call_for() -> Check {
    for (name, recording) in RECORDED {
        let child = recording.contains("\"_yi/subagent_update\"");
        let mut runtime = phone(recording)?;
        let cells = {
            let hub = runtime.state.hub.try_borrow()?;
            let thread = yd_ui::shown::thread(&hub, root::MAIN);
            thread.is_some_and(|thread| thread.transcript.cells().next().is_some())
        };
        assert_eq!(filled(&runtime)?, Some(Chat), "{name}: the chat fills it");
        // A first launch: Changes and Terminal pinned, and Logs, which this host sends none of.
        let ran = recording.contains("\"toolName\":\"bash\"");
        let fresh = ["chat", "changes", "terminal", "all"];
        assert_eq!(bar(&runtime), fresh, "{name}: a new bar");
        tap(&mut runtime, "narrow.bar.all")?;
        let tiles = tiles(&runtime);
        assert!(tiles.contains(&Chat), "{name}: {tiles:?}");
        assert_eq!(tiles.contains(&Agents), child, "{name}: a child agent");
        // A cell is worth its own pane only with a picture, but All lists every panel with
        // something in it, and a cell is something.
        assert_eq!(tiles.contains(&IPython), cells, "{name}: a kernel cell");
        // A command the agent ran is on the wire with what it printed: the terminal shows that.
        assert_eq!(tiles.contains(&Terminal), ran, "{name}: a command run");
        let hub = runtime.state.hub.try_borrow()?;
        let lacked = |kind: &&PaneKind| yd_panes::has::lacks(&hub, **kind).is_some();
        let fed = |kind: &&PaneKind| lacked(kind) && **kind != Terminal;
        assert_eq!(tiles.iter().find(fed), None, "{name}: a tile no host feeds");
    }
    Ok(())
}

/// Dies with nothing filling after Code's tile, or on any frame once `Fill` is said of the
/// pane that fills, and with Changes or Terminal pushed out of its place by Code.
#[test]
fn a_tile_fills_the_window_and_takes_the_bars_last_slot() -> Check {
    let mut runtime = unframed_at("shell/narrow-all-fed", SIZE)?;
    rest(&mut runtime);
    let opened = ["chat", "changes", "terminal", "files", "all"];
    assert_eq!(bar(&runtime), opened, "Files in the last slot");
    tap(&mut runtime, "narrow.all.code")?;
    assert_eq!(filled(&runtime)?, Some(Code));
    let code = ["chat", "changes", "terminal", "code", "all"];
    assert_eq!(
        bar(&runtime),
        code,
        "Code took the last slot, the pins stayed"
    );
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.changes")?;
    assert_eq!(bar(&runtime), code, "a pinned panel moves nothing");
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
        ["chat", "changes", "terminal", "all"],
        "a conversation takes no slot"
    );
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(title(&runtime)?, own, "back is the parent's chat");
    assert!(live(&runtime, "narrow.bar"), "not the thread list");
    Ok(())
}

/// Dies with the last slot's panel gone from the second session's bar: the bar is the person's
/// habit, one for every session, and a thread picked opens on its chat.
#[test]
fn the_bar_is_the_same_in_every_session_and_a_thread_picked_opens_on_its_chat() -> Check {
    let mut runtime = unframed_at("shell/narrow-all", SIZE)?;
    rest(&mut runtime);
    let held = bar(&runtime);
    assert_eq!(held.len(), 5, "a panel in the last slot: {held:?}");
    tap(&mut runtime, "narrow.bar.chat")?;
    tap(&mut runtime, "narrow.back")?;
    let other = "shell.thread.tidy-ci-cache-keys.sidebar-row";
    tap(&mut runtime, other)?;
    assert_eq!(title(&runtime)?, "Tidy CI cache keys");
    assert_eq!(filled(&runtime)?, Some(Chat));
    assert_eq!(bar(&runtime), held, "another session's bar");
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
    assert_eq!(
        bar(&runtime),
        ["chat", "changes", "terminal", "all"],
        "Trace came by no bar or All"
    );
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
/// result, the verb and the result columns sized for a Mac: the command takes the row first.
#[test]
fn a_phones_tool_row_gives_the_command_its_room_before_the_result() -> Check {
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
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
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

/// Dies with Chat and All pinned to the ends, then with each button a third: the buttons are a
/// fifth of the bar each, centred, as an iOS tab bar's are.
#[test]
fn the_bars_buttons_are_a_fifth_of_it_each_and_centred() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    let (tabs, bar) = tabs(&runtime)?;
    assert_eq!(tabs.len(), 4, "Chat, Changes, Terminal and All");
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

/// Dies with `["chat", "all"]`, the bar of empty slots: a first launch holds Changes and
/// Terminal in their places, and Logs, which this host sends none of, draws no button.
#[test]
fn a_first_launch_bar_holds_the_defaults_this_host_offers() -> Check {
    let runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    assert_eq!(bar(&runtime), ["chat", "changes", "terminal", "all"]);
    Ok(())
}

/// Sets the bar's setting to `panels`, each used later than the one before.
fn hold(runtime: &mut Runtime<Win>, panels: &'static [PaneKind]) {
    runtime.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            crate::shell::view::scenes::hold(&mut hub.model, panels);
        }
    });
    rest(runtime);
}

/// Dies with the bar unmoved by its setting, and then with Files drawn: a panel this host does
/// not offer (it sends no files) keeps the last slot but draws no button.
#[test]
fn a_panel_the_host_does_not_offer_takes_no_button() -> Check {
    let mut runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    hold(&mut runtime, &[Trace]);
    assert_eq!(
        bar(&runtime),
        ["chat", "changes", "terminal", "trace", "all"]
    );
    hold(&mut runtime, &[Files]);
    assert_eq!(bar(&runtime), ["chat", "changes", "terminal", "all"]);
    Ok(())
}

/// Dies with Agents in no slot after its tile, or Changes or Terminal moved by Trace's: a panel
/// opened from All takes the last slot, and the pinned ones keep theirs.
#[test]
fn a_panel_opened_from_all_enters_the_bar_and_the_others_keep_their_slots() -> Check {
    let mut runtime = phone_in(recording("tools-turn")?, usize::MAX, PRO)?;
    let open = |runtime: &mut Runtime<Win>, tile: &str| -> Check {
        tap(runtime, "narrow.bar.all")?;
        tap(runtime, &format!("narrow.all.{tile}"))
    };
    open(&mut runtime, "agents")?;
    let agents = ["chat", "changes", "terminal", "agents", "all"];
    assert_eq!(bar(&runtime), agents, "Logs' slot");
    open(&mut runtime, "trace")?;
    let trace = ["chat", "changes", "terminal", "trace", "all"];
    assert_eq!(bar(&runtime), trace, "the last slot, only");
    tap(&mut runtime, "narrow.bar.terminal")?;
    assert_eq!(bar(&runtime), trace, "a pinned panel used moves nothing");
    Ok(())
}

/// Dies with the defaults back after a restart: the bar is kept in the phone's settings file.
#[test]
fn the_bar_survives_a_restart() -> Check {
    let folder = std::env::temp_dir().join(format!("yd-bar-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let mut runtime = phone_kept(recording("tools-turn")?, usize::MAX, PRO, Some(&folder))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.agents")?;
    let held = bar(&runtime);
    assert_eq!(held, ["chat", "changes", "terminal", "agents", "all"]);
    drop(runtime);
    let file = folder.join("settings.json");
    for _ in 0..100 {
        let written = std::fs::read_to_string(&file).unwrap_or_default();
        if written.contains("phone.bar") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let again = phone_kept(recording("tools-turn")?, usize::MAX, PRO, Some(&folder))?;
    let after = bar(&again);
    std::fs::remove_dir_all(&folder)?;
    assert_eq!(after, held, "restarted");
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

/// Dies with Changes and Code listed as not sent on a phone whose host sends them, or Hosts
/// pressable though no host sends it: All groups a panel by what the host serves this app.
#[test]
fn all_lists_as_missing_only_what_the_host_does_not_serve() -> Check {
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
    for slug in ["changes", "code"] {
        assert!(
            !said(slug).contains("not on this device"),
            "{slug}: {}",
            said(slug)
        );
    }
    assert!(
        said("hosts").contains("not on this device"),
        "hosts: {}",
        said("hosts")
    );
    let texts: Vec<&str> = shown.iter().filter_map(|e| e.text.as_deref()).collect();
    assert!(
        texts.contains(&"Needs the Mac app"),
        "the plain heading: {texts:?}"
    );
    Ok(())
}

/// Dies with a news dot on Changes reading "0 files": a feed that failed brings its pane, but a
/// failure with nothing in it is no news, and its tile says it is not available.
#[test]
fn a_panel_with_nothing_in_it_carries_no_news_dot() -> Check {
    use yd_core::feed::{CHANGES, FeedEvent, FeedStatus};
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    runtime.update(|win, _| {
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
    let says = by_key(&shown, &format!("{row}.says")).and_then(|e| e.text.clone());
    let says = says.ok_or("Appearance says nothing of what it holds")?;
    assert!(says.contains("Yi Dark"), "the theme in use: {says}");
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
    // Trace took a slot in the bar when it was opened from All.
    tap(&mut runtime, "narrow.bar.trace")?;
    assert_eq!(at(&runtime)?.1, Some(Trace));
    assert!(!live(&runtime, "narrow.back"), "a bar tab has no back");
    swipe(&mut runtime, 2.0, 160.0);
    assert_eq!(at(&runtime)?.1, Some(Trace), "nor does a swipe move it");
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
/// Dies with the changed-settings view, or a search, opened from the bar's Settings with no back:
/// only the list of groups is a top level, and every view under it goes back to it.
#[test]
fn every_view_under_the_settings_list_goes_back_to_it() -> Check {
    use yd_panes::settings::pane::state::{State, Tab};
    let mut runtime = phone(include_str!("../../../../../../fixtures/wire/turn.jsonl"))?;
    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.settings")?;
    tap(&mut runtime, "narrow.back")?;
    tap(&mut runtime, "narrow.bar.settings")?;
    assert!(
        !live(&runtime, "narrow.back"),
        "the list from the bar has no back"
    );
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
        assert!(live(&runtime, "narrow.back"), "{view} has no back");
        tap(&mut runtime, "narrow.back")?;
        assert!(
            !live(&runtime, "narrow.back"),
            "{view}'s back is not the list"
        );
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
