//! Presses every row of every kind's menu, every button of every pane and every entry of the
//! command box, through the carry of the root it is given. Desktop's tests and the phone's run it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;

use rune::{Cx, El, ElementInfo, Env, Runtime, Tx, col, el};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{HELP, items, whole};
use yd_core::command::run::shown_path;
use yd_core::command::table::{Run, Target};
use yd_core::feed::SourceCmd;
use yd_core::ids::{CommandId, FeedId, PaneId};
use yd_core::kind::Kind;
use yd_core::msg::Effect;
use yd_core::pane::PaneKind;
use yd_core::reduce::threads::Workdir;
use yd_core::wire::replay::play;
use yd_panes::registry;
use yd_ui::grid_view::view::alone;
use yd_ui::menu::command_box::{self, Found, Ran};
use yd_ui::menu::context;
use yd_ui::overlay::pick;
use yd_ui::pane::{Scene, Stage};
use yd_ui::theme::scale;
use yd_ui::win::{Hub, Win};

type Fault = Box<dyn Error>;

/// Tall enough that no menu scrolls and every opened row is on screen.
const SIZE: (f32, f32) = (1200.0, 2400.0);
/// What an app says when nothing carries a press out.
const REFUSALS: [&str; 4] = [
    "available yet",
    "built yet",
    "carries this out",
    "cannot run on this now",
];

/// One root: what its window is before anything is drawn, and whether a finger presses it.
pub struct Root {
    pub init: fn() -> Win,
    pub touch: bool,
    /// Whether this app's source of a feed does the commands it is sent; else they come to nothing.
    pub does: fn(FeedId) -> bool,
}

thread_local! {
    /// The last command sent to a source that drops it, since the press before.
    static DROPPED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// How many effects the app sent.
    static SENT: Cell<usize> = const { Cell::new(0) };
}

/// One row pressed: where it is drawn, what it runs, its words, and why it did nothing.
#[derive(Debug, Default)]
pub struct Pressed {
    pub place: String,
    pub command: String,
    pub label: String,
    pub refused: Option<String>,
    /// The reason a row gives while it cannot run; such a row is not pressed.
    pub off: Option<String>,
}

impl Pressed {
    fn carried(&self) -> bool {
        self.refused.is_none() && self.off.is_none()
    }
}

/// The rows as lines, one a press, for a failing test.
fn table<'a>(pressed: impl Iterator<Item = &'a Pressed>) -> String {
    let mut out = String::new();
    for row in pressed {
        let end = match (&row.refused, &row.off) {
            (Some(said), _) => format!("REFUSED {said}"),
            (None, Some(why)) => format!("off: {why}"),
            (None, None) => "done".to_owned(),
        };
        let _ = writeln!(
            out,
            "{} | {} | {} | {end}",
            row.place, row.command, row.label
        );
    }
    out
}

/// The scene alone under the window's menus: what a pane's rows and a menu need, on any root.
fn draw(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let body = match hub.stage {
        Stage::Pane(kind) => alone(win, &hub, cx, kind),
        Stage::View(view) => view(win, &hub, cx),
        Stage::App => el().w_full().h_full(),
    };
    rune_kit::root(body, command_box::layer(win, &hub, cx))
}

fn started(root: &Root, scene: &Scene) -> Result<Runtime<Win>, Fault> {
    let win = (root.init)();
    {
        let mut hub = win.hub.try_borrow_mut()?;
        hub.scenes = registry::scenes().collect();
        hub.stage = scene.stage;
        (scene.setup)(&mut hub);
        listen(root, &mut hub);
        if root.touch {
            hub.model.tokens = scale::phone(hub.model.tokens.clone(), 1.0);
        }
    }
    let mut runtime = Runtime::new(win, draw, SIZE, Env::new(true, 1.0));
    settle(&mut runtime);
    Ok(runtime)
}

/// Enough frames for a press to be heard and answered. A scene with a turn running never rests.
const FRAMES: usize = 3;

fn settle(runtime: &mut Runtime<Win>) {
    runtime.update(|_, _| {});
    for _ in 0..FRAMES {
        if !runtime.frame(1.0 / 30.0) {
            break;
        }
    }
}

fn live(runtime: &Runtime<Win>) -> Vec<ElementInfo> {
    let mut all = runtime.elements();
    all.retain(|element| !element.exiting);
    all
}

fn keyed<'a>(all: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    all.iter()
        .find(|element| element.key.as_deref() == Some(key))
}

fn tap(runtime: &mut Runtime<Win>, key: &str) -> bool {
    let all = live(runtime);
    let Some([x, y, w, h]) = keyed(&all, key).map(|element| element.rect) else {
        return false;
    };
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    DROPPED.set(None);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
    true
}

/// The words on screen that say a press did nothing, or the source that dropped it.
fn refusal(runtime: &Runtime<Win>) -> Option<String> {
    if let Some(dropped) = DROPPED.take() {
        return Some(dropped);
    }
    let all = live(runtime);
    let words = all.iter().filter_map(|element| element.text.as_deref());
    let mut refused = words.filter(|said| REFUSALS.iter().any(|not| said.contains(not)));
    refused.next().map(str::to_owned)
}

/// The words drawn in `outer`, which are its parts in the tree: what floats over it is not.
fn inside(all: &[ElementInfo], outer: &ElementInfo) -> Vec<String> {
    let head = [outer.path.as_str(), "/"].concat();
    let own = |element: &&ElementInfo| {
        element.path == outer.path || element.path.starts_with(head.as_str())
    };
    let held = all.iter().filter(own);
    held.filter_map(|element| element.text.clone()).collect()
}

/// Every scene of every pane, in the order of the pane table.
fn scenes() -> impl Iterator<Item = &'static Scene> {
    registry::scenes().filter(|scene| !matches!(scene.stage, Stage::App))
}

/// The app's own window with nothing played: the panes its grid opens with are things too.
static APP: Scene = Scene {
    name: "the app",
    stage: Stage::App,
    setup: |_| {},
};

/// A file of a chat that works in a copy of its own, so there is another folder to show.
static COPY: Scene = Scene {
    name: "a copy",
    stage: Stage::Pane(PaneKind::Code),
    setup: |hub| {
        let file = scenes().find(|scene| scene.name == "code/unsaved");
        file.into_iter().for_each(|scene| (scene.setup)(hub));
        for thread in hub.model.wire.threads.values_mut() {
            let cwd = "/work/lanes/é".to_owned();
            thread.workdir = Some(Workdir { cwd, lane: None });
        }
    },
};

/// Three projects in a saved order, the newest between the others: it can move both ways.
static PROJECTS: Scene = Scene {
    name: "three projects",
    stage: Stage::App,
    setup: |hub| {
        let lists = include_str!("../../../../fixtures/wire/projects.jsonl");
        let _ = play(&mut hub.model, lists);
    },
};

/// The first thing of each kind a scene shows. A session, a folder, a pane and the open file
/// are drawn by no pane, so they are named from the scene's threads, grid and tabs.
fn things(runtime: &Runtime<Win>) -> Result<Vec<Thing>, Fault> {
    let hub = runtime.state.hub.try_borrow()?;
    let keys = live(runtime).into_iter().filter_map(|element| element.key);
    let drawn = keys.filter_map(|key| pick::thing_at(&hub, &key));
    let session = hub.model.wire.listed().first().copied();
    let folder = session.and_then(|thread| Address::new(Kind::Place, &thread.cwd).ok());
    let session = session.and_then(|thread| thread.address().ok());
    let pane = hub.model.grid.panes.first();
    let pane = pane.and_then(|pane| Address::new(Kind::Pane, pane.id.0.to_string()).ok());
    let file = shown_path(&hub.model, PaneId(0));
    let file = file.and_then(|path| Address::new(Kind::File, path).ok());
    let named = [session, folder, pane, file].into_iter().flatten();
    let named = named.map(|address| Thing::at(&hub.model, address));
    let mut seen = BTreeSet::new();
    let first = drawn.chain(named).filter(|thing| seen.insert(thing.kind()));
    Ok(first.collect())
}

/// Opens the menu on `thing`, as a right-click or a held finger does.
fn opened(runtime: &mut Runtime<Win>, thing: &Thing) -> Result<Vec<ElementInfo>, Fault> {
    let thing = thing.clone();
    runtime.update(move |win, _| {
        let window = win.window;
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            context::open_in(&mut hub, window, [40.0, 40.0], thing);
        }
    });
    settle(runtime);
    let ours = [".row.", ".ask."].map(|part| [context::KEY, part].concat());
    let mut all = live(runtime);
    all.retain(|element| {
        let key = element.key.as_deref().unwrap_or_default();
        ours.iter().any(|ours| key.starts_with(ours.as_str()))
    });
    Ok(all)
}

/// Every row of every kind's menu, pressed in scene after scene until one press is carried out.
/// A kind whose own rows no scene can show fails.
pub fn menus(root: &Root) -> Result<Vec<Pressed>, Fault> {
    let mut pressed: BTreeMap<(&str, String), Pressed> = BTreeMap::new();
    for scene in scenes().chain([&APP, &COPY, &PROJECTS]) {
        let mut runtime = started(root, scene)?;
        let mut used = false;
        for thing in things(&runtime)? {
            let kind = thing.kind().slug();
            for row in opened(&mut runtime, &thing)? {
                let key = row.key.unwrap_or_default();
                let command = key.trim_start_matches(context::KEY);
                let command = command.trim_start_matches(".row.");
                let command = command.trim_start_matches(".ask.").to_owned();
                let at = (kind, command.clone());
                let had = pressed.get(&at);
                if had.is_some_and(Pressed::carried) {
                    continue;
                }
                let mut now = opened(&mut runtime, &thing)?;
                // A row pressed before may have taken this one away: it is tried from the start.
                if used && keyed(&now, &key).is_none_or(|row| row.disabled) {
                    used = false;
                    runtime = started(root, scene)?;
                    now = opened(&mut runtime, &thing)?;
                }
                let Some(row) = keyed(&now, &key) else {
                    continue;
                };
                let words = inside(&live(&runtime), row);
                let why = words.get(1).cloned().unwrap_or_default();
                let row = Pressed {
                    place: format!("menu {kind}"),
                    command,
                    label: words.first().cloned().unwrap_or_default(),
                    ..press(&mut runtime, row, why)
                };
                used |= row.off.is_none();
                if had.is_none_or(|had| row.carried() || had.off.is_some()) {
                    pressed.insert(at, row);
                }
            }
        }
    }
    for kind in Kind::ALL {
        if !items(*kind).is_empty() && !pressed.keys().any(|(at, _)| *at == kind.slug()) {
            let row = Pressed {
                place: format!("menu {}", kind.slug()),
                refused: Some("no scene draws one, so its rows are not tried".to_owned()),
                ..Pressed::default()
            };
            pressed.insert((kind.slug(), String::new()), row);
        }
    }
    let helps = HELP.iter().map(|item| (Kind::Lines, item));
    let wholes = Kind::ALL.iter().flat_map(|kind| {
        let groups = whole(*kind).into_iter().flatten().copied().flatten();
        groups.map(|item| (*kind, item))
    });
    for (kind, item) in helps.chain(wholes) {
        let command = item.command.0.to_owned();
        pressed
            .entry((kind.slug(), command.clone()))
            .or_insert_with(|| Pressed {
                place: format!("menu {}", kind.slug()),
                command,
                refused: Some("no scene offers it".to_owned()),
                ..Pressed::default()
            });
    }
    Ok(pressed.into_values().collect())
}

/// Presses `row` unless it is off, and says what came of it. `why` is what it gives for being off.
fn press(runtime: &mut Runtime<Win>, row: &ElementInfo, why: String) -> Pressed {
    let off = row.disabled.then_some(why);
    if off.is_none() {
        tap(runtime, row.key.as_deref().unwrap_or_default());
    }
    Pressed {
        refused: refusal(runtime).filter(|_| off.is_none()),
        off,
        ..Pressed::default()
    }
}

/// The command `key` ends with, when the element so keyed is a button that runs it.
fn runs(ids: &[CommandId], key: &str) -> Option<CommandId> {
    let ends = |id: &&CommandId| {
        key.strip_suffix(id.0)
            .is_some_and(|head| head.ends_with('.'))
    };
    let ours = !key.starts_with("window.");
    ids.iter().filter(ends).find(|_| ours).copied()
}

/// The rows of a scene a button is tried on before it counts as refused there: a scene's rows are
/// a record, and the agent or the file of one may be nowhere.
const TRIES: usize = 3;

/// Every button a pane draws for a command, pressed until one press is carried out.
pub fn buttons(root: &Root) -> Result<Vec<Pressed>, Fault> {
    let mut pressed: BTreeMap<(&str, CommandId), Pressed> = BTreeMap::new();
    let mut dead_ones = Vec::new();
    let mut flipped = BTreeSet::new();
    // Rows whose press showed no button in a scene: a panel's next scene does not press them again,
    // as the 144 rows of Themes, in three scenes, were a third of this walk.
    let mut quiet: BTreeSet<String> = BTreeSet::new();
    for scene in scenes() {
        let Stage::Pane(kind) = scene.stage else {
            continue;
        };
        let mut unpressed = None;
        let mut tried: BTreeMap<CommandId, usize> = BTreeMap::new();
        let mut runtime = started(root, scene)?;
        let ids: Vec<CommandId> = {
            let hub = runtime.state.hub.try_borrow()?;
            let table = command_box::table(&hub);
            table.iter().map(|command| command.id).collect()
        };
        let rows = live(&runtime).into_iter().filter_map(|element| element.key);
        let rows = rows.filter(|key| key.contains(".row.") && !quiet.contains(key));
        let rows: BTreeSet<String> = rows.collect();
        for row in std::iter::once(None).chain(rows.into_iter().map(Some)) {
            if let Some(row) = &row {
                tap(&mut runtime, row);
            }
            let keys = live(&runtime).into_iter().filter_map(|element| element.key);
            let open: Vec<(String, CommandId)> = keys
                .filter_map(|key| runs(&ids, &key).map(|id| (key, id)))
                .collect();
            let shows: BTreeSet<CommandId> = open.iter().map(|(_, id)| *id).collect();
            match (&row, &unpressed) {
                (Some(row), Some(before)) if shows.is_subset(before) => {
                    quiet.insert(row.clone());
                }
                (None, _) => unpressed = Some(shows),
                _ => {}
            }
            for key in switches(&live(&runtime)) {
                if !flipped.insert(key.clone()) {
                    continue;
                }
                let mut runtime = started(root, scene)?;
                if let Some(row) = &row {
                    tap(&mut runtime, row);
                }
                if let Some(dead) = still(&mut runtime, &key) {
                    dead_ones.push(Pressed {
                        place: format!("pane {}", kind.slug()),
                        command: "a switch".to_owned(),
                        label: key,
                        refused: Some(dead.to_owned()),
                        off: None,
                    });
                }
            }
            for (key, id) in open {
                let at = (kind.slug(), id);
                let had = pressed.get(&at);
                let tries = tried.entry(id).or_default();
                if had.is_some_and(Pressed::carried) || *tries >= TRIES {
                    continue;
                }
                *tries += 1;
                let mut runtime = started(root, scene)?;
                if let Some(row) = &row {
                    tap(&mut runtime, row);
                }
                let all = live(&runtime);
                let Some(button) = keyed(&all, &key) else {
                    continue;
                };
                let why = button.accessible_name.clone().unwrap_or_default();
                let row = Pressed {
                    place: format!("pane {}", kind.slug()),
                    command: id.0.to_owned(),
                    label: inside(&all, button).join(" "),
                    ..press(&mut runtime, button, why)
                };
                if had.is_none_or(|had| row.carried() || had.off.is_some()) {
                    pressed.insert(at, row);
                }
            }
        }
    }
    Ok(pressed.into_values().chain(dead_ones).collect())
}

/// Every button drawn over a file, its timeline and clashes too, each pressed on a window of its
/// own. A button of one place is known by its key less what it numbers.
pub fn controls(root: &Root) -> Result<Vec<Pressed>, Fault> {
    let mut pressed: BTreeMap<(&str, String), Pressed> = BTreeMap::new();
    let files = |scene: &&Scene| matches!(scene.stage, Stage::Pane(PaneKind::Code));
    for scene in scenes().filter(files) {
        let drawn = live(&started(root, scene)?);
        // The one picked of a list has nothing more to do, and a scene's pane is in no grid.
        let ours = |e: &&ElementInfo| e.role == "button" && !e.item_selected;
        for button in drawn.iter().filter(ours) {
            let key = button.key.as_deref().unwrap_or_default();
            if key.is_empty() || key.contains(".pane-") {
                continue;
            }
            let named: String = key.chars().filter(|c| !c.is_ascii_digit()).collect();
            let at = (scene.name, named);
            if pressed.contains_key(&at) {
                continue;
            }
            let why = button.label.clone().unwrap_or_default();
            let mut row = Pressed {
                place: scene.name.to_owned(),
                command: key.split_once('.').map_or(key, |(_, part)| part).to_owned(),
                label: inside(&drawn, button).join(" "),
                off: button.disabled.then_some(why),
                ..Pressed::default()
            };
            if row.off.is_none() {
                row.refused = idle(&mut started(root, scene)?, key)?.map(str::to_owned);
            }
            // What it does is seen only in the app's grid or with a server: a test presses it there.
            if ALONE.contains(&row.command.as_str()) {
                row.off = row.refused.take();
            }
            pressed.insert(at, row);
        }
    }
    Ok(pressed.into_values().collect())
}

/// Frames enough for a tooltip to be up.
const REST: usize = 45;

/// [`still`], where a press may also change what is kept and wait for a host to answer. The
/// pointer is over the button first: its tooltip is no answer to a press.
fn idle(runtime: &mut Runtime<Win>, key: &str) -> Result<Option<&'static str>, Fault> {
    let kept = |runtime: &Runtime<Win>| -> Result<_, Fault> {
        let hub = runtime.state.hub.try_borrow()?;
        let (model, wire) = (&hub.model, &hub.model.wire);
        let of_file = (wire.drafts.clone(), wire.pasts.clone(), wire.langs.clone());
        Ok((
            of_file,
            model.tables.clone(),
            model.attached.clone(),
            model.grid.clone(),
        ))
    };
    if let Some([x, y, w, h]) = keyed(&live(runtime), key).map(|e| e.rect) {
        runtime.pointer_move(x + w / 2.0, y + h / 2.0);
        for _ in 0..REST {
            runtime.frame(1.0 / 30.0);
        }
    }
    let before = kept(runtime)?;
    let still = still(runtime, key);
    Ok(still.filter(|_| kept(runtime).is_ok_and(|now| now == before)))
}

/// The switches drawn, each known by the knob in it.
fn switches(all: &[ElementInfo]) -> Vec<String> {
    let keys = all.iter().filter_map(|element| element.key.as_deref());
    keys.filter_map(|key| key.strip_suffix(".knob").map(str::to_owned))
        .collect()
}

/// Why a press on the switch `key` came to nothing: nothing moved, was said or was sent.
fn still(runtime: &mut Runtime<Win>, key: &str) -> Option<&'static str> {
    let drawn = |runtime: &Runtime<Win>| {
        let all = live(runtime).into_iter();
        all.map(|e| (e.key, e.text, e.rect)).collect::<Vec<_>>()
    };
    let (before, sent) = (drawn(runtime), SENT.get());
    tap(runtime, key);
    (drawn(runtime) == before && SENT.get() == sent).then_some("a switch with nothing behind it")
}

/// Hears what the app sends its sources, and keeps a command its source of that feed drops.
fn listen(root: &Root, hub: &mut Hub) {
    let does = root.does;
    hub.set_sink(move |effect| {
        SENT.set(SENT.get() + 1);
        if let Effect::Source(feed, SourceCmd::Run(run)) = effect
            && !does(feed)
        {
            let said = format!("the {} source drops {}", feed.source, run.command.0);
            DROPPED.set(Some(said));
        }
    });
}

/// Every command the command box lists, each run on a window of its own.
pub fn entries(root: &Root) -> Result<Vec<Pressed>, Fault> {
    let win = (root.init)();
    let listed = command_box::search(&*win.hub.try_borrow()?, win.window, "");
    let mut pressed = Vec::new();
    for found in listed {
        let Found::Command(id, title, _) = found else {
            continue;
        };
        let win = (root.init)();
        listen(root, &mut *win.hub.try_borrow_mut()?);
        let mut runtime = Runtime::new(win, draw, SIZE, Env::new(true, 1.0));
        DROPPED.set(None);
        let ran = std::rc::Rc::new(std::cell::Cell::new(None));
        let heard = std::rc::Rc::clone(&ran);
        runtime.update(move |win: &mut Win, tx: &mut Tx| {
            heard.set(Some(command_box::run(win, tx, Run::new(id))));
        });
        let off = {
            let win = (root.init)();
            let hub = win.hub.try_borrow()?;
            command_box::why(&hub, win.window, id, &Target::App).map(str::to_owned)
        };
        let done = off.is_some() || ran.get() == Some(Ran::Done);
        let refused = (!done).then(|| format!("{:?}", ran.get()));
        let refused = refused.or_else(|| DROPPED.take());
        pressed.push(Pressed {
            place: "command box".to_owned(),
            command: id.0.to_owned(),
            label: title.into_owned(),
            refused,
            off,
        });
    }
    Ok(pressed)
}

/// What an element says of itself when nothing is behind it yet.
const LATER: [&str; 4] = ["not built yet", "not available yet", "coming", ": later"];

/// Every element of every pane that says it is for later, by its words, its name or its help.
pub fn promises(root: &Root) -> Result<Vec<String>, Fault> {
    let mut found = Vec::new();
    for scene in scenes() {
        let runtime = started(root, scene)?;
        for element in live(&runtime) {
            let said = [&element.text, &element.label, &element.accessible_name];
            for said in said.into_iter().flatten() {
                if LATER.iter().any(|later| said.contains(later)) {
                    found.push(format!("{}: {said}", scene.name));
                }
            }
        }
    }
    Ok(found)
}

/// The buttons over a file that do nothing in a scene alone, each with its test in [`LIVE`].
const ALONE: [&str; 3] = ["tree", "state.code.pick-file", "fix-bar.apply"];

/// The rows no scene can run, each with the test that runs it: one needs a second window, a file
/// on disk or a session under way. A row that is off in every scene and not named here fails.
const LIVE: [(&str, &str); 37] = [
    (
        "tree",
        "the_tree_opens_on_the_file_and_back_returns_to_its_place_and_words",
    ),
    (
        "state.code.pick-file",
        "an_empty_code_panel_picks_a_file_from_files",
    ),
    (
        "fix-bar.apply",
        "a_rest_on_a_name_shows_its_card_and_fix_changes_the_words",
    ),
    ("undo", "undo_takes_back_only_what_was_typed_here"),
    (
        "help.rename",
        "a_rename_starts_from_the_name_and_is_one_step_to_undo",
    ),
    (
        "save",
        "a_press_begins_typing_there_and_save_writes_the_file",
    ),
    ("window.cycle", "windows::hub::tests::apart"),
    ("design.hand", "design::pane::tests"),
    (
        "code.save",
        "a_press_begins_typing_there_and_save_writes_the_file",
    ),
    (
        "code.who-wrote",
        "a_line_names_what_wrote_it_and_leads_to_the_change",
    ),
    (
        "code.find",
        "find_steps_through_the_matches_and_replaces_them",
    ),
    (
        "debug.pause",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.step-over",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.step-in",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.step-out",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.restart",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.stop",
        "a_press_steps_and_a_running_program_can_be_paused_and_stopped_but_not_stepped",
    ),
    (
        "debug.break",
        "a_file_typed_into_keeps_them_and_f9_works_on_the_carets_line",
    ),
    ("code.caret-below", "a_second_caret_is_a_command_with_a_key"),
    ("lsp.complete", "completions_come_back_when_asked_for"),
    (
        "lsp.explain",
        "a_card_opened_from_the_menu_goes_with_a_touch_outside_it",
    ),
    ("lsp.definition", "shell::view::tests::tools"),
    (
        "lsp.rename",
        "what_the_menu_opens_over_a_read_file_closes_again",
    ),
    (
        "lsp.quick-fix",
        "what_the_menu_opens_over_a_read_file_closes_again",
    ),
    (
        "lsp.outline",
        "what_the_menu_opens_over_a_read_file_closes_again",
    ),
    (
        "lsp.symbols",
        "what_the_menu_opens_over_a_read_file_closes_again",
    ),
    (
        "lsp.problems",
        "what_the_menu_opens_over_a_read_file_closes_again",
    ),
    ("lsp.format", "code_view::help::tests::meanwhile"),
    ("findings.accept-all", "findings::pane::tests"),
    ("finding.fix-now", "findings::pane::tests"),
    ("finding.allow-test", "findings::pane::tests"),
    (
        "finding.open-agent",
        "a_step_and_a_finding_open_their_agent",
    ),
    ("trace.open-thread", "a_step_and_a_finding_open_their_agent"),
    ("lines.put-back", "lines_are_put_back_only_after_a_question"),
    ("lines.references", "shell::view::tests::tools"),
    ("lines.which-turn", "the_rows_that_name_a_turn_open_it"),
    ("plugins.open-source", "shell::view::tests::outside"),
];

/// Fails with every row that was refused, one a line.
pub fn all_carried(pressed: &[Pressed]) -> Result<(), Fault> {
    let shut = |r: &&Pressed| r.off.is_some() && !LIVE.iter().any(|(id, _)| *id == r.command);
    let refused = pressed.iter().filter(|r| r.refused.is_some() || shut(r));
    let refused: Vec<&Pressed> = refused.collect();
    match (pressed.len(), refused.len()) {
        (0, _) => Err("no row was pressed".into()),
        (_, 0) => Ok(()),
        (_, n) => Err(format!(
            "{n} rows do nothing when pressed\n{}",
            table(refused.into_iter())
        )
        .into()),
    }
}
