//! The new-chat page: a greeting, one big box, the project it works in, the threads waiting
//! on you as cards (record 3.3).

use std::io::Write as _;
use std::path::{Path, PathBuf};

use rune::{
    Align, Cursor, Cx, El, FileDialogOptions, PopupItem, PopupMenu, TextCase, TextEdit, TextStyle,
    Tx, col, el, row, text, text_input,
};
use rune_kit::{Menu, MenuItem, Placement};
use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::feed::CHANGES;
use yd_core::ids::{FeedId, Millis, RowId, SettingKey, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::model::Model;
use yd_core::msg::{Msg, step};
use yd_core::reduce::step::commands::CHECKOUT;
use yd_core::reduce::threads::{Status, Thread, Want};
use yd_core::row::{Row, Rows};
use yd_core::settings::schema::SettingValue;
use yd_core::settings::store::{PROJECTS, SettingsMsg};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs::FOLDER;
use yd_ui::kit::icons::{DOWN, glyph};
use yd_ui::kit::status::thread_dot;
use yd_ui::pane::{PaneCx, SCENE_PANE, Scene, Stage};
use yd_ui::shown::Refused;
use yd_ui::theme::look::{BODY, LABEL, READ_GREETING, TITLE, colour, kit};
use yd_ui::theme::scale::{HIT, LINE_SOFT, SOFT, zoom};
use yd_ui::win::{Hub, Win, dispatch};

use crate::chat::composer::{Composer, Form, Send, drawn, lists, refused};
use crate::chat::messages::line;
use crate::chat_doc::view::{SIDE, WIDTH, top};
use crate::far::elsewhere;

const KEY: &str = "new-chat";
/// Thread cards shown: the row of three the record draws.
pub const MAX_CARDS: usize = 3;
/// The narrowest a card is drawn: with no room for three, the cards wrap, one a row on a phone,
/// where three columns cut every word.
const CARD_MIN: f32 = 200.0;
const CHIP: TextStyle = TextStyle::new(11.5, 400.0).lh(16.0);
const SECTION: TextStyle = LABEL.tracking(0.63);
const HINT: &str = "Describe it, paste an error, or drop a file or screenshot";
/// The greeting on a phone: 28 points on the glass under its zoom, a title's size there.
const PHONE_GREETING: TextStyle = TextStyle {
    size: 20.0,
    line_height: 25.0,
    tracking: -0.4,
    ..READ_GREETING
};
const FINDINGS: FeedId = FeedId::new("findings");

/// The project chip: a press lists the recent folders and "Choose a folder…".
pub const PROJECT: &str = "new-chat.project";
/// The menu row that opens the Mac's folder chooser.
pub const CHOOSE: &str = "choose";
/// Recent folders the project menu lists.
pub const MAX_RECENT: usize = 8;
/// The branch chip: a press lists the repository's checkouts a new thread can work in.
pub const BRANCH: &str = "new-chat.branch";
/// The branch menu's row for a checkout of the thread's own, cut from the repository's base.
pub const OWN: &str = "own";

/// The folder the app was started in, when that is not `/`: a launch from a terminal in a
/// project. Kept in the hub under no pane; the app sets it as it starts.
#[derive(Debug, Clone, Default)]
pub struct StartedIn(pub Option<String>);

pub const SCENES: &[Scene] = &[Scene {
    name: "new-chat/mockup",
    stage: Stage::View(page),
    setup: scene::mockup,
}];

/// What a card says a thread wants, and the word its status opens with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub thread: ThreadId,
    pub title: String,
    pub body: String,
    pub status: String,
    pub dot: yd_core::row::Dot,
}

/// `words` as a sentence: a full stop added unless it already ends one.
fn sentence(words: &str) -> String {
    let words = line(words, 160);
    if words.ends_with(['.', '?', '!']) {
        words
    } else {
        format!("{words}.")
    }
}

/// `now` under a minute, else minutes, hours, days.
fn age(since: Millis, now: Millis) -> String {
    match now.0.saturating_sub(since.0) / 60_000 {
        0 => "now".to_owned(),
        m @ 1..60 => format!("{m}m"),
        m @ 60..1440 => format!("{}h", m / 60),
        m => format!("{}d", m / 1440),
    }
}

/// The threads waiting on you, newest ask first, then those at work, at most [`MAX_CARDS`].
pub fn waiting(model: &Model) -> Vec<Waiting> {
    let wire = &model.wire;
    let title = |thread: &Thread| {
        thread
            .title
            .clone()
            .unwrap_or_else(|| "Untitled".to_owned())
    };
    let mut out: Vec<Waiting> = Vec::new();
    for alert in wire.attention().alerts {
        if out.iter().any(|w| w.thread == alert.thread) {
            continue;
        }
        let Some(thread) = wire.threads.get(&alert.thread) else {
            continue;
        };
        let (body, word) = match &alert.want {
            Want::Approval(_) => (
                format!("{} One press to allow.", sentence(&alert.detail)),
                "needs you",
            ),
            Want::NeedsYou => {
                let asked = thread.transcript.last_words().unwrap_or_default();
                (format!("Asks: {}", line(&asked, 160)), "asks you")
            }
            Want::Child(_) => (sentence(&alert.detail), "needs you"),
            Want::Failed | Want::Done => continue,
        };
        out.push(Waiting {
            thread: alert.thread.clone(),
            title: title(thread),
            body,
            status: format!("{word} · {}", age(alert.since, model.now)),
            dot: yd_core::row::Dot::Need,
        });
    }
    for id in wire.attention().working {
        let Some(thread) = wire.threads.get(&id) else {
            continue;
        };
        if out.iter().any(|w| w.thread == id) || wire.status(&id) != Status::Working {
            continue;
        }
        let doing = thread.transcript.last_words().unwrap_or_default();
        out.push(Waiting {
            thread: id.clone(),
            title: title(thread),
            body: format!("{} Nothing needed.", sentence(&doing)),
            status: format!("working · {}", age(thread.last_activity, model.now)),
            dot: yd_core::row::Dot::Work,
        });
    }
    out.truncate(MAX_CARDS);
    out
}

/// A 24 tall chip: 11.5 dim on the raised fill, with a chevron when it opens a menu.
fn chip(tokens: &Tokens, words: &str, menu: bool) -> El {
    let chip = row()
        .h(HIT.of(tokens).max(24.0))
        .px(9.0)
        .gap(5.0)
        .center_y()
        .radius(5.0)
        .fill(colour(tokens.raised))
        .child(text(words.to_owned()).font(CHIP).color(colour(tokens.dim)))
        .children(menu.then(|| glyph(&DOWN, 10.0, tokens.dim)));
    if menu {
        chip.cursor(Cursor::Pointer)
    } else {
        chip
    }
}

/// The folder a phone's new chat starts in, among its box's buttons: a press lists the others.
pub(crate) fn capsule(tokens: &Tokens, folder: &str) -> El {
    let (words, label) = match name(folder) {
        "" => ("Choose a folder", "Project: none".to_owned()),
        project => (project, format!("Project: {project}")),
    };
    let chip = row()
        .key(PROJECT)
        .label(label)
        .h(HIT.of(tokens))
        .px(6.0)
        .gap(5.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .on_press(projects)
        .child(glyph(&FOLDER, 13.0, tokens.dim))
        .child(
            text(words.to_owned())
                .font(CHIP)
                .color(colour(tokens.fg))
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(glyph(&DOWN, 10.0, tokens.dim));
    let trigger = el().key(format!("{FOLDERS}-trigger"));
    trigger.shrink().min_w(0.0).child(chip)
}

fn section(tokens: &Tokens, words: &str) -> El {
    text(words.to_owned())
        .font(SECTION)
        .text_case(TextCase::Uppercase)
        .color(colour(tokens.faint))
        .mt(6.0)
}

fn card(tokens: &Tokens, waiting: &Waiting) -> El {
    let id = waiting.thread.clone();
    col()
        .key(format!(
            "{KEY}.card.{}",
            waiting.thread.as_str().replace('/', ":")
        ))
        .w_full()
        .min_w(0.0)
        .px(11.0)
        .py(10.0)
        .gap(4.0)
        .radius(11.0)
        .fill(colour(SOFT.of(tokens)))
        .border(1.0, colour(LINE_SOFT.of(tokens)))
        .cursor(Cursor::Pointer)
        .on_press(move |win: &mut Win| yd_ui::shown::show(win, id.clone()))
        .child(
            text(waiting.title.clone())
                .font(TITLE)
                .color(colour(tokens.fg))
                .truncate(),
        )
        .child(
            text(waiting.body.clone())
                .font(BODY.lh(15.5))
                .color(colour(tokens.dim))
                .wrap(),
        )
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(thread_dot(tokens, waiting.dot, 8.0, true))
                .child(
                    text(waiting.status.clone())
                        .font(LABEL)
                        .color(colour(tokens.faint)),
                ),
        )
}

/// The folders a new thread may start in, newest first, at most [`MAX_RECENT`]: known, then
/// listed. A missing folder is dropped on this machine only; a far host's are never here.
pub fn recent(hub: &Hub) -> Vec<String> {
    let far = elsewhere(&hub.model).is_some();
    let known = hub.model.settings.projects().into_iter();
    let listed = hub.model.wire.listed();
    let mut listed: Vec<&Thread> = listed.into_iter().collect();
    listed.sort_by_key(|thread| std::cmp::Reverse(thread.last_activity));
    // A thread's own checkout is not a project: its `cwd` is the project it came from.
    let threads = listed.into_iter().map(|t| t.cwd.clone());
    let mut out: Vec<String> = Vec::new();
    for folder in known.chain(threads) {
        if out.len() >= MAX_RECENT {
            break;
        }
        // Incident: a checkout of Yi's, named "0", was offered as a project and a thread ran in it.
        let lane = folder.contains(yd_core::address::LANES);
        if !folder.is_empty()
            && !lane
            && !out.contains(&folder)
            && (far || Path::new(&folder).is_dir())
        {
            out.push(folder);
        }
    }
    out
}

/// The folder a new thread starts in: chosen, else the shown thread's project, else where the
/// app started, else the newest project, else home (not for a far host: it is this machine's).
pub fn folder(hub: &Hub, window: WindowId) -> Option<String> {
    let chosen = yd_ui::shown::chosen(hub, window).map(str::to_owned);
    // A session a phone saved has no folder until its host lists it.
    let cwd = || yd_ui::shown::thread(hub, window).map(|t| t.cwd.clone());
    let shown = || cwd().filter(|cwd| !cwd.is_empty());
    // The folder the app was launched in is this machine's, and a far host has no such folder.
    let started = || {
        let launched = hub.panes.get::<StartedIn>(None).and_then(|s| s.0.clone());
        launched.filter(|_| elsewhere(&hub.model).is_none())
    };
    let recent = || recent(hub).into_iter().next();
    let home = || {
        std::env::var("HOME")
            .ok()
            .filter(|_| elsewhere(&hub.model).is_none())
    };
    chosen
        .or_else(shown)
        .or_else(started)
        .or_else(recent)
        .or_else(home)
}

/// A folder's name: its last part.
pub fn name(folder: &str) -> &str {
    folder
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(folder)
}

/// Keeps `folder` first among the known projects, in the settings file.
pub fn record(win: &Win, folder: &str) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let value = hub.model.settings.with_project(folder);
    known(&mut hub, value);
}

/// When the known projects were last looked at, and what they were then.
#[derive(Default)]
struct Looked {
    at: Option<f64>,
    projects: Vec<String>,
}

/// Drops each known project whose folder is gone, so no poll asks for its threads again;
/// looked at once a second, and as soon as the list changes. The poll calls it.
pub fn forget_gone(win: &Win, now: f64) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if elsewhere(&hub.model).is_some() {
        return;
    }
    let projects = hub.model.settings.projects();
    let Some(looked) = hub.panes.get_mut::<Looked>(None) else {
        return;
    };
    let due = looked.projects != projects || looked.at.is_none_or(|at| now - at >= 1.0);
    if !due {
        return;
    }
    let there = projects.iter().filter(|folder| Path::new(folder).is_dir());
    let there: Vec<String> = there.cloned().collect();
    *looked = Looked {
        at: Some(now),
        projects: there.clone(),
    };
    if there.len() < projects.len() {
        known(&mut hub, yd_core::settings::store::projects_value(&there));
    }
}

/// Sets the known projects, kept in the settings file.
fn known(hub: &mut Hub, value: SettingValue) {
    let key = SettingKey::new(PROJECTS);
    step(
        &mut hub.model,
        Msg::Settings(SettingsMsg::Set(key.clone(), Some(value))),
    );
    if let Err(why) = crate::settings::pane::file::keep(hub, &key) {
        let _ = writeln!(
            std::io::stderr(),
            "yi-desktop: the project was not kept: {why}"
        );
    }
}

/// Shows New chat on `folder`, and keeps it among the known projects.
pub fn pick(win: &mut Win, tx: &mut Tx, folder: String) {
    set_typing(win, false);
    record(win, &folder);
    yd_ui::shown::choose(win, folder);
    tx.focus_when_shown("new-chat.composer.input", false);
}

/// Opens the Mac's folder chooser; the folder chosen is New chat's.
pub fn choose_folder(win: &mut Win, tx: &mut Tx) {
    let at = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| folder(&hub, win.window));
    let options = FileDialogOptions {
        title: "Choose a Project Folder".to_owned(),
        directory: at.map(PathBuf::from),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |win: &mut Win, chosen, tx: &mut Tx| {
        let chosen = chosen.ok().flatten();
        if let Some(folder) = chosen.as_deref().and_then(Path::to_str) {
            pick(win, tx, folder.to_owned());
        }
    });
}

/// The project menu under the chip: the recent folders, then the chooser. A phone draws its
/// own ([`folders`]); the Mac's is the system's.
fn projects(win: &mut Win, tx: &mut Tx) {
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    if yd_ui::grid_view::view::narrow::of(&hub, win.window).is_some() {
        drop(hub);
        return set_folders(win, true);
    }
    let current = folder(&hub, win.window);
    let recent = recent(&hub);
    let far = elsewhere(&hub.model).map(str::to_owned);
    drop(hub);
    let items = recent.iter().map(|folder| {
        let item = PopupItem::new(folder.clone(), name(folder));
        item.checked(current.as_ref() == Some(folder))
    });
    let mut menu = PopupMenu::new().items(items);
    if !recent.is_empty() {
        menu = menu.separator();
    }
    // Incident: on iOS the chooser opens the phone's Files app, and what it picked went to the
    // host as the session's `cwd`. A far host's folders are typed, not chosen here.
    let last = match &far {
        Some(host) => PopupItem::new(CHOOSE, format!("Another folder on {host}…")),
        None => PopupItem::new(CHOOSE, "Choose a folder…"),
    };
    let menu = menu.item(last);
    tx.popup_menu(
        menu,
        PROJECT,
        |win: &mut Win, picked, tx: &mut Tx| match picked {
            Some(CHOOSE) if far_host(win) => typing(win, tx),
            Some(CHOOSE) => choose_folder(win, tx),
            Some(folder) => pick(win, tx, folder.to_owned()),
            None => {}
        },
    );
}

/// The phone's folder menu, keyed so its anchor is `{FOLDERS}-trigger`.
pub const FOLDERS: &str = "new-chat.folders";
/// The recent folders a phone's menu lists before More….
const SHOWN: usize = 6;

/// Whether a phone's folder menu is open.
#[derive(Default)]
struct Folders(bool);

fn set_folders(win: &Win, on: bool) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(open) = hub.panes.get_mut::<Folders>(None)
    {
        open.0 = on;
    }
}

/// Another folder: typed on a far host, the chooser on this Mac.
fn other(win: &mut Win, tx: &mut Tx) {
    set_folders(win, false);
    if far_host(win) {
        // The host's folders are New chat's to list, wherever the menu was opened.
        yd_ui::shown::start(win);
        yd_ui::grid_view::view::narrow::opened(win);
        typing(win, tx);
    } else {
        choose_folder(win, tx);
    }
}

/// Where a folder sits, as the dim line under its name.
fn parent(folder: &str) -> String {
    let up = Path::new(folder)
        .parent()
        .map(Path::display)
        .map(|p| p.to_string());
    tilde(&up.unwrap_or_default())
}

/// `path` with its home spelled `~`. The home is the host's, not this device's, so any
/// `/Users/<name>` or `/home/<name>` reads as `~`.
pub fn tilde(path: &str) -> String {
    let mut parts = path.splitn(4, '/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(""), Some("Users" | "home"), Some(_), None) => "~".to_owned(),
        (Some(""), Some("Users" | "home"), Some(_), Some(rest)) => format!("~/{rest}"),
        _ => path.to_owned(),
    }
}

/// A phone's folder menu, as an iOS menu is: the recent folders over where each sits, the
/// current one checked, More… past six, then another folder. It is as wide as its longest row.
pub fn folders(win: &Win, hub: &Hub, layer: &mut Vec<El>) {
    if !hub.panes.get::<Folders>(None).is_some_and(|open| open.0) {
        return;
    }
    let current = folder(hub, win.window);
    let recent = recent(hub);
    let last = match elsewhere(&hub.model) {
        Some(host) => format!("Other folder on {host}…"),
        None => "Other folder…".to_owned(),
    };
    let mut menu = Menu::new(FOLDERS)
        .label("Project folder")
        .open(true)
        .placement(Placement::Bottom)
        .min_width(160.0)
        .max_width(240.0)
        .boundary(yd_ui::menu::popup::SAFE)
        .on_close(|win: &mut Win| set_folders(win, false));
    for each in recent.iter().take(SHOWN) {
        let picked = each.clone();
        let item = MenuItem::new(name(each))
            .key(format!("{FOLDERS}.{}", name(each)))
            .icon(&FOLDER)
            .description(parent(each))
            .checked(current.as_ref() == Some(each))
            .on_select_tx(move |win: &mut Win, tx: &mut Tx| {
                set_folders(win, false);
                pick(win, tx, picked.clone());
            });
        menu = menu.item(item);
    }
    if recent.len() > SHOWN {
        let more = MenuItem::new("More…").key(format!("{FOLDERS}.more"));
        menu = menu.item(more.on_select_tx(other));
    }
    if !recent.is_empty() {
        menu = menu.separator();
    }
    let last = MenuItem::new(last).key(format!("{FOLDERS}.other"));
    menu.item(last.on_select_tx(other))
        .build_overlay(&kit(&hub.model.tokens), layer);
}

/// The field a far host's folder is typed in, by the key it is drawn with and the name Rune keeps
/// its edit under.
pub const HOST_FOLDER: &str = "new-chat.host-folder";

/// Whether the window asked to type another folder on the far host.
#[derive(Default)]
struct Typing(bool);

fn far_host(win: &Win) -> bool {
    win.hub
        .try_borrow()
        .is_ok_and(|hub| elsewhere(&hub.model).is_some())
}

fn set_typing(win: &Win, on: bool) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(typing) = hub.panes.get_mut::<Typing>(None)
    {
        typing.0 = on;
    }
}

/// "Another folder" on a far host: its folders, from its home, and the field a path is typed in.
fn typing(win: &mut Win, _: &mut Tx) {
    set_typing(win, true);
    super::browse::open(win, "");
}

/// The typed folder on the host: New chat starts there, as a pick from the menu does.
fn typed(win: &mut Win, tx: &mut Tx) {
    let edit = win
        .edits
        .entry((Some(SCENE_PANE), HOST_FOLDER))
        .or_default();
    let folder = edit.text.trim().to_owned();
    if folder.is_empty() {
        return;
    }
    edit.clear();
    pick(win, tx, folder);
}

/// The one-line field for a folder on `host`.
fn host_folder(win: &Win, tokens: &Tokens, host: &str) -> El {
    let blank = TextEdit::new("");
    let edit = win.edits.get(&(Some(SCENE_PANE), HOST_FOLDER));
    let hint = format!("Folder on {host}");
    text_input(edit.unwrap_or(&blank), CHIP)
        .key(HOST_FOLDER)
        .single_line()
        .label(hint.clone())
        .placeholder(hint, colour(tokens.faint))
        .h(24.0)
        .grow(1.0)
        .min_w(0.0)
        .color(colour(tokens.fg))
        .caret(colour(tokens.fg), a11y::selection(tokens))
        .on_edit(|win: &mut Win| {
            win.edits
                .entry((Some(SCENE_PANE), HOST_FOLDER))
                .or_default()
        })
        .on_submit(typed)
}

/// The branch a new thread starts on: the repository's base, else its branch.
fn branch(model: &Model) -> Option<String> {
    let table = model.tables.get(CHANGES)?;
    let repo: &Row = table.find(&RowId::new("repo"))?;
    let name = repo.words("base").or_else(|| repo.words("branch"))?;
    // Incident: a phone's host names its base by commit, and the chip read "on branch 629762f0".
    let commit = name.len() >= 7 && name.chars().all(|c| c.is_ascii_hexdigit());
    (!commit).then(|| line(name, 60))
}

/// The repository's checkouts a new thread can work in, `(branch, path)`, as git lists them.
fn checkouts(model: &Model) -> Vec<(String, String)> {
    let Some(table) = model.tables.get(CHANGES) else {
        return Vec::new();
    };
    let rows = (0..table.len()).filter_map(|i| table.get(i));
    let named = rows.filter_map(|row| {
        let branch = row.id.as_str().strip_prefix("checkout:")?;
        Some((branch.to_owned(), row.words("path")?.to_owned()))
    });
    named.collect()
}

/// The checkout New chat picked in `folder`, when it is one git still lists.
fn picked(model: &Model, folder: &str) -> Option<(String, String)> {
    let (_, path) = model
        .wire
        .checkout
        .as_ref()
        .filter(|(at, _)| at == folder)?;
    checkouts(model).into_iter().find(|(_, at)| at == path)
}

/// The branch menu: a checkout of the thread's own from the base, then each checkout.
fn branches(win: &mut Win, tx: &mut Tx) {
    let Ok(hub) = win.hub.try_borrow() else {
        return;
    };
    let folder = folder(&hub, win.window).unwrap_or_default();
    let base = branch(&hub.model).unwrap_or_default();
    let (all, chosen) = (checkouts(&hub.model), picked(&hub.model, &folder));
    drop(hub);
    let own = PopupItem::new(OWN, format!("{base}, in a checkout of its own"));
    let mut menu = PopupMenu::new()
        .item(own.checked(chosen.is_none()))
        .separator();
    for (branch, path) in &all {
        let item = PopupItem::new(path.clone(), format!("{branch}, in {}", name(path)));
        menu = menu.item(item.checked(chosen.as_ref().is_some_and(|(_, at)| at == path)));
    }
    tx.popup_menu(menu, BRANCH, move |win: &mut Win, choice, _tx: &mut Tx| {
        let Some(choice) = choice else { return };
        let Ok(place) = Address::new(Kind::Place, &folder) else {
            return;
        };
        let run = Run {
            text: (choice != OWN).then(|| choice.to_owned()),
            ..Run::new(CHECKOUT).on(Target::Thing(place))
        };
        dispatch(win, Msg::Command(Route::Wire, run));
    });
}

/// The page under its title, as its scene draws it alone.
pub fn page(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let folder = folder(hub, win.window).unwrap_or_default();
    col()
        .w_full()
        .h_full()
        .child(top(&hub.model.tokens, "New chat", name(&folder)))
        .child(body(win, hub, cx))
}

/// New chat's box: what is typed in it starts a thread in `folder`. A phone's is the pane's,
/// which fits its width, and blank as an iOS message field is.
fn composer(win: &Win, hub: &Hub, cx: &mut Cx<Win>, folder: &str) -> El {
    let tokens = &hub.model.tokens;
    let pane = PaneCx {
        hub,
        pane: SCENE_PANE,
        focused: true,
        edits: Some(&win.edits),
    };
    let kept = yd_ui::grid_view::view::narrow::of(hub, win.window);
    // A scene poses its own insets, as the narrow view reads them.
    let posed = kept.and_then(|one| one.insets);
    let ([over, _, under, _], keyboard) =
        posed.unwrap_or_else(|| (cx.safe_area(), cx.keyboard_inset()));
    // Invariant: the window's size is in the view's zoomed points, its insets in the window's.
    let left = cx.window_size().1 - (over + under.max(keyboard)) / zoom(tokens);
    let (form, hint, room) = match kept.is_some() {
        true => (Form::Pane, "", left),
        false => (Form::Reading { gap: 22.0 }, HINT, 0.0),
    };
    let fresh = hub.model.wire.fresh();
    let composer = Composer {
        key: KEY,
        pane: SCENE_PANE,
        tokens,
        thread: yd_ui::shown::thread(hub, win.window),
        starting: &fresh,
        draft: drawn(&pane),
        refused: refused(&pane),
        queued: Vec::new(),
        joining: (0, true),
        recall: Vec::new(),
        held: false,
        files: None,
        hint,
        advising: false,
        stopping: false,
        rewrite: None,
        improve: hub.model.wire.improving(),
        search: None,
        unattached: pane
            .state::<crate::chat::composer::Unattached>()
            .and_then(|kept| kept.0.as_deref()),
        again: None,
        back: None,
        skills: lists::known(&hub.model.wire, folder),
        limits: None,
        watching: None,
        secret: None,
        form,
        room,
        send: Send::New(folder.to_owned()),
    };
    composer.view()
}

/// Why the last send started nothing, in the bad colour; the words stay in the box. What was
/// wanted is not asked for once it is there: a `folder` to start in, or the host.
fn refusal(hub: &Hub, window: WindowId, folder: &str) -> Option<El> {
    let host = elsewhere(&hub.model);
    let said = match yd_ui::shown::refusal(hub, window)? {
        Refused::Said(said) => said.clone(),
        Refused::NoFolder if folder.is_empty() => match host {
            Some(host) => format!("Pick a folder on {host} first"),
            None => "Pick a folder first".to_owned(),
        },
        Refused::Away if hub.model.wire.offline() => {
            let host = host.unwrap_or("The host");
            format!("{host} is not answering. Send again once it does.")
        }
        Refused::NoFolder | Refused::Away => return None,
    };
    let said = text(said).key(format!("{KEY}.refusal"));
    let ink = colour(hub.model.tokens.bad);
    Some(said.font(CHIP).color(ink).wrap())
}

/// New chat's box alone, under a phone's session list: the same draft and folder as the page's.
pub fn dock(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let folder = folder(hub, win.window).unwrap_or_default();
    col()
        .key(format!("{KEY}.dock"))
        .w_full()
        .px(8.0)
        .pb(6.0)
        .gap(4.0)
        .children(refusal(hub, win.window, &folder))
        .child(composer(win, hub, cx, &folder))
}

/// The page below the window's top bar: the greeting, the box, the project and the cards.
pub fn body(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let tokens = &hub.model.tokens;
    let model = &hub.model;
    let pane = PaneCx {
        hub,
        pane: SCENE_PANE,
        focused: true,
        edits: Some(&win.edits),
    };
    let folder = folder(hub, win.window).unwrap_or_default();
    let project = name(&folder).to_owned();
    let narrow = yd_ui::grid_view::view::narrow::of(hub, win.window).is_some();
    let greeting = match narrow {
        true => PHONE_GREETING,
        false => READ_GREETING,
    };
    // A phone's draft takes the greeting's room, so a long one grows clear of the keyboard.
    let typed = narrow && drawn(&pane).is_some_and(|draft| !draft.text.is_empty());
    let findings = model.tables.get(FINDINGS).map_or(0, |t| t.len());
    // A far host's folders are typed: the field stands where the chip cannot, and beside it once
    // "Another folder" asked for it.
    let far = elsewhere(model);
    let asked = hub.panes.get::<Typing>(None).is_some_and(|typing| typing.0);
    let ask = folder.is_empty() || asked;
    let context = row()
        .w_full()
        .flex_wrap()
        .justify_center()
        .gap(6.0)
        // A phone's folder is among its box's buttons.
        .children((!project.is_empty() && !narrow).then(|| {
            chip(tokens, &project, true)
                .key(PROJECT)
                .label(format!("Project: {project}"))
                .help(folder.clone())
                .on_press(projects)
        }))
        .children(
            far.filter(|_| ask)
                .map(|host| host_folder(win, tokens, host)),
        )
        .children(far.filter(|_| ask && !asked).map(|host| {
            chip(tokens, &format!("Browse {host}"), false)
                .key(super::browse::OPEN)
                .cursor(Cursor::Pointer)
                .on_press(typing)
        }))
        .children(branch(model).map(|base| {
            let on = picked(model, &folder).map_or(base, |(branch, _)| line(&branch, 60));
            let menu = !checkouts(model).is_empty();
            let label = match on.as_str() {
                "(detached)" => "detached head".to_owned(),
                on => format!("on branch {on}"),
            };
            let chip = chip(tokens, &label, menu).key(BRANCH);
            if menu { chip.on_press(branches) } else { chip }
        }))
        .children((findings > 0).then(|| {
            let noun = if findings == 1 { "finding" } else { "findings" };
            chip(tokens, &format!("{findings} {noun} open"), false)
        }));
    let cards = waiting(model);
    let column = col()
        .key(format!("{KEY}.chat-column"))
        .w_full()
        .max_w(WIDTH)
        .px(SIDE)
        .gap(14.0)
        .children((!typed).then(|| {
            row()
                .w_full()
                .justify_center()
                .child(crate::chat::orb::mark(tokens, crate::chat::orb::SIDE, 1.0))
        }))
        .children((!typed).then(|| {
            text("What are we working on?")
                .font(greeting)
                .color(colour(tokens.fg))
                .wrap()
                .align(Align::Center)
                .w_full()
                .mb(4.0)
        }))
        .children(crate::chat::tray::view(&pane))
        .child(composer(win, hub, cx, &folder))
        .children(refusal(hub, win.window, &folder))
        .child(context)
        .children(
            far.filter(|_| asked)
                .map(|host| super::browse::view(model, tokens, host, pick)),
        )
        .children((!cards.is_empty()).then(|| section(tokens, "Pick up where you left off")))
        .children((!cards.is_empty()).then(|| {
            el().w_full()
                .auto_fit_columns(CARD_MIN)
                .gap(10.0)
                .children(cards.iter().map(|w| card(tokens, w)))
        }));
    col().w_full().grow(1.0).min_h(0.0).center().child(column)
}

mod scene {
    //! New chat over the mockup's three threads: one asks to run a command, one asks a
    //! question, one is at work.

    use yd_core::feed::{CHANGES, FeedEvent};
    use yd_core::msg::{Msg, step};
    use yd_core::row::rows_from_json;
    use yd_ui::win::Hub;

    use super::FINDINGS;
    use crate::chat_doc::view::scene::{NOW, OPTIONS, Script, assistant, quote, recv, send, words};

    const RATE: &str = "rate-limit-the-upload-endpoint";
    const COLD: &str = "why-is-cold-start-900-ms";
    const MIGRATE: &str = "migrate-sessions-to-uuids";
    const TIDY: &str = "tidy-ci-cache-keys";
    const MINUTE: u64 = 60_000;
    const FOUND: &str = include_str!("../../../../fixtures/mockup/findings.rows.json");
    /// The project's repository: the branch it is on and the base a new thread starts from.
    const REPO: &str = r#"[{"id":"repo","cells":{"branch":{"text":"rate-limit-uploads"},"base":{"text":"main"},"project":{"text":"atlas-api"}}}]"#;

    fn session(id: &str, title: &str, state: &str, last: u64) -> String {
        format!(
            r#"{{"sessionId":"{id}","cwd":"/work/atlas-api","title":{},"_meta":{{"yi":{{"unseen":0,"lastState":"{state}","lastEventMs":{last},"pinnedMs":null}}}}}}"#,
            quote(title)
        )
    }

    /// What the server replays of a thread: its last answer, stored at `at`.
    fn said(hub: &mut Hub, thread: &'static str, at: u64, text: &str) {
        let message = assistant(&words(text), 0, "0");
        let mut s = Script {
            hub,
            thread,
            seq: 0,
        };
        s.at(at).set(&format!(
            r#""sessionUpdate":"_yi/replay","contextWindow":200000,"from":0,"goal":null,"todos":null,"entries":[{{"type":"message","id":"m1","message":{message},"parentId":null,"seq":1,"timestamp":{at}}}]"#
        ));
    }

    pub(super) fn mockup(hub: &mut Hub) {
        let sessions = [
            session(
                RATE,
                "Rate-limit the upload endpoint",
                "requires_action",
                NOW,
            ),
            session(
                COLD,
                "Why is cold start 900 ms?",
                "requires_action",
                NOW - 11 * MINUTE,
            ),
            session(
                MIGRATE,
                "Migrate sessions to UUIDs",
                "running",
                NOW - 3 * MINUTE,
            ),
            session(TIDY, "Tidy CI cache keys", "idle", NOW - 2_880 * MINUTE),
        ]
        .join(",");
        {
            let mut s = Script {
                hub: &mut *hub,
                thread: RATE,
                seq: 0,
            };
            s.at(NOW - 12 * MINUTE)
                .line(&recv(
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0.1041.0"}}}"#,
                ))
                .line(&send(r#"{"jsonrpc":"2.0","id":2,"method":"session/list","params":{}}"#))
                .line(&recv(&format!(
                    r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessions":[{sessions}]}}}}"#
                )));
        }
        said(hub, COLD, NOW - 11 * MINUTE, "profile the release build?");
        said(hub, MIGRATE, NOW - 3 * MINUTE, "Editing the migration");
        let mut s = Script {
            hub: &mut *hub,
            thread: RATE,
            seq: 0,
        };
        s.at(NOW)
            .set(&format!(
                r#""sessionUpdate":"_yi/config","contextWindow":200000,"configOptions":{OPTIONS}"#
            ))
            .line(&recv(&format!(
                r#"{{"jsonrpc":"2.0","id":"perm_{RATE}_1","method":"session/request_permission","params":{{"sessionId":"{RATE}","title":"bash requires permission","description":"Wants to run cargo test","options":[{{"optionId":"allow_once","name":"Allow once","kind":"allow_once"}},{{"optionId":"reject_once","name":"Reject","kind":"reject_once"}}]}}}}"#
            )));
        let rows = |text: &str| rows_from_json(text).unwrap_or_default();
        step(
            &mut hub.model,
            Msg::Feed(FINDINGS, FeedEvent::Reset(rows(FOUND))),
        );
        for repo in rows(REPO) {
            step(&mut hub.model, Msg::Feed(CHANGES, FeedEvent::Upsert(repo)));
        }
        let defaults = [
            ("mode", "supervised"),
            ("model", "anthropic/claude-opus-5-5"),
            ("thought_level", "high"),
        ];
        hub.model.wire.defaults = (defaults.iter())
            .map(|(id, value)| ((*id).to_owned(), (*value).to_owned()))
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use rune::{Env, Runtime};
    use yd_core::ids::WindowId;
    use yd_ui::win::{Hub, Win};

    use super::{scene, waiting};

    type Check = Result<(), Box<dyn Error>>;

    fn hub() -> Result<yd_ui::win::Shared, Box<dyn Error>> {
        static DEFS: [&yd_ui::pane::PaneDef; 1] = [&crate::chat::DEF];
        let hub = Hub::new(&DEFS, Vec::new());
        scene::mockup(&mut *hub.try_borrow_mut()?);
        Ok(hub)
    }

    #[test]
    fn the_threads_waiting_on_you_come_first_then_one_at_work() -> Check {
        let hub = hub()?;
        let hub = hub.try_borrow()?;
        let cards = waiting(&hub.model);
        let said: Vec<(&str, &str)> = cards
            .iter()
            .map(|c| (c.body.as_str(), c.status.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                (
                    "Wants to run cargo test. One press to allow.",
                    "needs you · now"
                ),
                ("Asks: profile the release build?", "asks you · 11m"),
                ("Editing the migration. Nothing needed.", "working · 3m"),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_press_on_a_card_opens_its_thread() -> Check {
        fn root(win: &Win, cx: &mut rune::Cx<Win>) -> rune::El {
            match win.hub.try_borrow() {
                Ok(hub) => super::page(win, &hub, cx),
                Err(_) => rune::col(),
            }
        }
        let mut rt = Runtime::new(
            Win::new(hub()?, WindowId(0)),
            root,
            (1192.0, 712.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        let key = "new-chat.card.why-is-cold-start-900-ms";
        let tree = rt.elements();
        let card = tree.iter().find(|e| e.key.as_deref() == Some(key));
        let [x, y, w, h] = card.ok_or("no card")?.rect;
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        rt.frame(0.016);
        let hub = rt.state.hub.try_borrow()?;
        let shown = yd_ui::shown::thread(&hub, WindowId(0)).map(|t| t.id.as_str().to_owned());
        assert_eq!(shown.as_deref(), Some("why-is-cold-start-900-ms"));
        Ok(())
    }
}
