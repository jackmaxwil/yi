//! The shell's scenes, built by playing the mockup's threads through the wire reducer.

use rune::{Cx, El};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::feed::{FeedEvent, FeedStatus, LSP};
use yd_core::grid::layout::Point;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{Millis, PaneId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::DebugAsk;
use yd_core::row::{Dot, Row, Value};
use yd_core::wire::replay::play;
use yd_panes::code_view::edit::scenes as code;
use yd_ui::grid_view::carried::{Carried, Hands};
use yd_ui::grid_view::view::narrow::{self, Screen};
use yd_ui::grid_view::view::{Grip, Grips};
use yd_ui::menu::context;
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::win::{Hub, Win};

use crate::root::MAIN;
use crate::shell::view::{JUST_CHAT, change};

/// The mockup's threads, list, forks, replay and options as a server recording: one line
/// a frame, its times counted back from [`NOW`].
const MOCKUP: &str = include_str!("../mockup.jsonl");
/// A real turn whose command was allowed and ran.
const ALLOWED: &str = include_str!("../../../../../fixtures/wire/approval-allow.jsonl");
/// A real server with no thread: it is up and lists none.
const EMPTY: &str = include_str!("../../../../../fixtures/wire/empty-list.jsonl");
/// A real server's turn whose child asked its parent, was answered and finished.
const ASKS: &str = include_str!("../../../../../fixtures/wire/child-ask.jsonl");
/// A real server's turn whose replies read from cache, ending on a question, then its answer.
const CACHED: &str = include_str!("../../../../../fixtures/wire/ask-goal.jsonl");
/// A real server's turn of eight tool calls, a long `git … && printf …` command first.
const TOOLS: &str = include_str!("../../../../../fixtures/wire/tools-turn.jsonl");
/// A real server's kernel cells: output, a picture, an error.
const KERNEL: &str = include_str!("../../../../../fixtures/wire/kernel-cells.jsonl");
/// A real server's turn whose child, `sleeper`, was stopped from the app.
const STOPPED: &str = include_str!("../../../../../fixtures/wire/child-turn.jsonl");
/// A real server's three projects in a saved order, a session in each.
const PROJECTS: &str = include_str!("../../../../../fixtures/wire/projects.jsonl");
/// The mockup's clock, the moment its ages are read at: 14 November, 17:58:44.
pub const NOW: Millis = Millis(1_794_679_124_000);
/// The thread the recording shows first.
const SHOWN: &str = "rate-limit-the-upload-endpoint";
/// The panes of Everything, each with the scene that builds its mockup state. Chat is
/// first: its scene makes the thread the others then read.
const BUILT: [(PaneKind, &str); 8] = [
    (PaneKind::Chat, "chat/mockup"),
    (PaneKind::Files, "files/mockup"),
    (PaneKind::Changes, "changes/mockup"),
    (PaneKind::Terminal, "terminal/mockup"),
    (PaneKind::Code, "code/mockup"),
    (PaneKind::Web, "web/mockup"),
    (PaneKind::Remote, "desktop/mockup"),
    (PaneKind::Report, "report/mockup"),
];

pub const SCENES: &[Scene] = &[
    Scene {
        name: "shell/mockup",
        stage: Stage::App,
        setup: mockup,
    },
    Scene {
        name: "shell/cached",
        stage: Stage::App,
        setup: cached,
    },
    Scene {
        name: "shell/pinned",
        stage: Stage::App,
        setup: pinned,
    },
    Scene {
        name: "shell/hidden",
        stage: Stage::App,
        setup: hidden,
    },
    Scene {
        name: "shell/just-chat",
        stage: Stage::App,
        setup: just_chat,
    },
    Scene {
        name: "shell/places",
        stage: Stage::App,
        setup: places,
    },
    Scene {
        name: "shell/empty",
        stage: Stage::App,
        setup: empty,
    },
    Scene {
        name: "shell/everything",
        stage: Stage::App,
        setup: everything,
    },
    Scene {
        name: "shell/child-chat",
        stage: Stage::App,
        setup: child_chat,
    },
    Scene {
        name: "shell/made",
        stage: Stage::App,
        setup: made,
    },
    Scene {
        name: "shell/reading",
        stage: Stage::App,
        setup: reading,
    },
    Scene {
        name: "shell/panes",
        stage: Stage::App,
        setup: panes,
    },
    Scene {
        name: "shell/carrying",
        stage: Stage::App,
        setup: carrying,
    },
    Scene {
        name: "shell/pointed",
        stage: Stage::App,
        setup: pointed,
    },
    Scene {
        name: "shell/thread-list",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_threads,
    },
    Scene {
        name: "shell/projects",
        stage: Stage::App,
        setup: |hub| projects(hub, false),
    },
    Scene {
        name: "shell/narrow-projects",
        stage: Stage::View(phone_menu),
        setup: |hub| projects(hub, true),
    },
    Scene {
        name: "shell/narrow",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone,
    },
    Scene {
        name: "shell/narrow-composer",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_composer,
    },
    Scene {
        name: "shell/narrow-approval",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_approval,
    },
    Scene {
        name: "shell/narrow-keyboard",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_keyboard,
    },
    Scene {
        name: "shell/narrow-all",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_all,
    },
    Scene {
        name: "shell/narrow-all-fed",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_all_fed,
    },
    Scene {
        name: "shell/narrow-tools",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_tools,
    },
    Scene {
        name: "shell/narrow-again",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/again"),
    },
    Scene {
        name: "shell/narrow-spec-missing",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/spec-missing"),
    },
    Scene {
        name: "shell/narrow-plan-needs-you",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/plan-needs-you"),
    },
    Scene {
        name: "shell/narrow-plan-groups",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/plan-groups"),
    },
    Scene {
        name: "shell/narrow-menu",
        stage: Stage::View(phone_menu),
        setup: phone_lines_menu,
    },
    Scene {
        name: "shell/narrow-page",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/page"),
    },
    Scene {
        name: "shell/narrow-work-going",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-going"),
    },
    Scene {
        name: "shell/narrow-work-trail",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-trail"),
    },
    Scene {
        name: "shell/narrow-work-trail-thinking",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-trail-thinking"),
    },
    Scene {
        name: "shell/narrow-work-done",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-done"),
    },
    Scene {
        name: "shell/narrow-work-open",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-open"),
    },
    Scene {
        name: "shell/narrow-work-rows",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| worked(hub, "chat/work-rows"),
    },
    Scene {
        name: "shell/narrow-told",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_told,
    },
    Scene {
        name: "shell/narrow-bar",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_bar,
    },
    Scene {
        name: "shell/narrow-kernel",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_kernel,
    },
    Scene {
        name: "shell/narrow-changes",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_changes,
    },
    Scene {
        name: "shell/narrow-bring",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| {
            phone_changes(hub);
            yd_panes::changes::pane::scenes::brings(hub, 3);
        },
    },
    Scene {
        name: "shell/narrow-commit",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_commit,
    },
    Scene {
        name: "shell/narrow-file",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| _ = phone_file(hub, |hub| code::on_phone(hub, false)),
    },
    Scene {
        name: "shell/narrow-file-typed",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| {
            phone_file(hub, |hub| code::on_phone(hub, true));
            narrow::edit(hub, MAIN, |one| one.insets = Some((INSETS, KEYBOARD)));
        },
    },
    Scene {
        name: "shell/narrow-file-long",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| _ = phone_file(hub, code::long),
    },
    Scene {
        name: "shell/narrow-file-menu",
        stage: Stage::View(phone_menu),
        setup: phone_file_menu,
    },
    Scene {
        name: "shell/narrow-file-failed",
        stage: Stage::View(phone_menu),
        setup: phone_file_failed,
    },
    Scene {
        name: "shell/narrow-switch",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_switch,
    },
    Scene {
        name: "shell/narrow-list",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone_threads,
    },
    Scene {
        name: "shell/narrow-list-setting",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Settings, "settings/list"),
    },
    Scene {
        name: "shell/narrow-asked",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Chat, "chat/asked"),
    },
    Scene {
        name: "shell/narrow-skills",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Chat, "chat/skills"),
    },
    Scene {
        name: "shell/narrow-limits",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Chat, "chat/limits"),
    },
    Scene {
        name: "shell/narrow-watching",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Chat, "chat/watching"),
    },
    Scene {
        name: "shell/narrow-secret",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Chat, "chat/secret"),
    },
    Scene {
        name: "shell/narrow-servers",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Settings, "settings/servers"),
    },
    Scene {
        name: "shell/narrow-update",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Settings, "settings/update"),
    },
    Scene {
        name: "shell/narrow-settings",
        stage: Stage::View(yd_panes::compact::view),
        setup: |hub| panel_on_phone(hub, PaneKind::Settings, "settings/groups"),
    },
    Scene {
        name: "shell/ipad-narrow",
        stage: Stage::View(yd_panes::compact::view),
        setup: phone,
    },
    Scene {
        name: "shell/ipad-wide",
        stage: Stage::View(ipad),
        setup: ipad_wide,
    },
    Scene {
        name: "shell/ipad-list-setting",
        stage: Stage::View(ipad),
        setup: |hub| ipad_settings(hub, "settings/list"),
    },
    Scene {
        name: "shell/ipad-update",
        stage: Stage::View(ipad),
        setup: |hub| ipad_settings(hub, "settings/update"),
    },
    Scene {
        name: "shell/new-chat",
        stage: Stage::App,
        setup: new_chat,
    },
];

/// The status bar's git row and the mockup's repositories, as the git feed reports them.
fn repositories() -> Vec<Row> {
    vec![
        Row::new("repo")
            .text("project", "atlas-api")
            .text("branch", "rate-limit-uploads")
            .text("ahead", "2")
            .text("behind", "0")
            .text("commit", "a1b9f3e")
            .text("base", "main")
            .text("added", "54")
            .text("removed", "1"),
        Row::new("repo.storefront")
            .text("project", "storefront")
            .text("base", "main"),
    ]
}

/// Invariant: a fork takes the clock as its last activity, so the list plays at clock zero;
/// an ask counts its wait from the clock, so it arrives once the clock is set.
fn played(hub: &mut Hub, recording: &str) {
    let ask = |line: &&str| line.contains("session/request_permission");
    let listed: Vec<&str> = recording.lines().filter(|line| !ask(line)).collect();
    let asks: Vec<&str> = recording.lines().filter(ask).collect();
    for (part, clock) in [(listed, Some(NOW)), (asks, None)] {
        if play(&mut hub.model, &part.join("\n")).is_err() {
            return;
        }
        if let Some(now) = clock {
            step(&mut hub.model, Msg::Tick(now));
        }
    }
    // The app a scene stands for has asked all it asks of a thread as it shows.
    let threads = hub.model.wire.listed();
    let threads: Vec<ThreadId> = threads.iter().map(|thread| thread.id.clone()).collect();
    for thread in threads {
        step(&mut hub.model, Msg::Debug(thread, Box::new(DebugAsk::Look)));
    }
}

pub fn mockup(hub: &mut Hub) {
    played(hub, MOCKUP);
    git(hub);
}

/// An iPhone's safe area: the status bar and island over, the home bar under.
const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];
/// An iPhone's keyboard, in points from the bottom of the window.
pub(crate) const KEYBOARD: f32 = 336.0;

/// A phone's window on the chat scene `chat` builds and the mockup's threads: no feed of this
/// Mac's, the chat alone in a narrow window, tokens sized for a finger, a phone's insets.
fn on_phone(hub: &mut Hub, chat: &'static str) {
    crate::root::blank(hub, MAIN);
    let thread = built(hub, &[(PaneKind::Chat, chat)]);
    narrowed(hub, thread);
}

/// A phone's window on the chat scene `chat` alone, none of the mockup's agents beside it.
fn worked(hub: &mut Hub, chat: &'static str) {
    crate::root::blank(hub, MAIN);
    let mut scenes = yd_panes::registry::scenes();
    if let Some(scene) = scenes.find(|scene| scene.name == chat) {
        (scene.setup)(hub);
    }
    if let Some(pane) = hub
        .model
        .grid
        .panes
        .iter()
        .find(|p| p.kind == PaneKind::Chat)
    {
        hub.panes.adopt(SCENE_PANE, pane.id);
    }
    let thread = hub.model.wire.threads.keys().next().cloned();
    narrowed(hub, thread);
}

/// The window as a phone's: its thread picked, phone tokens, narrow, an
/// iPhone's insets.
fn narrowed(hub: &mut Hub, thread: Option<ThreadId>) {
    if let Some(thread) = thread {
        yd_ui::shown::pick(hub, MAIN, thread);
    }
    hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
    narrow::set(hub, MAIN, true);
    narrow::edit(hub, MAIN, |one| one.insets = Some((INSETS, 0.0)));
}

/// A real recording in a phone's window, the session it made shown.
fn recorded_on_phone(hub: &mut Hub, recording: &str) {
    crate::root::blank(hub, MAIN);
    let _ = play(&mut hub.model, recording);
    let thread = hub.model.wire.threads.keys().next().cloned();
    narrowed(hub, thread);
}

/// The projects in the order Yi keeps, the middle one's menu open over them.
fn projects(hub: &mut Hub, narrow: bool) {
    if narrow {
        recorded_on_phone(hub, PROJECTS);
        narrow::edit(hub, MAIN, |one| one.screen = Screen::Threads);
    } else {
        let _ = play(&mut hub.model, PROJECTS);
    }
    if let Ok(place) = Address::new(Kind::Place, "/Users/me/work/atlas-api") {
        let at = if narrow { [40.0, 220.0] } else { [60.0, 180.0] };
        context::open_in(hub, MAIN, at, Thing::at(&hub.model, place));
    }
}

/// A phone's chat with the menu of a changed line open over it.
fn phone_lines_menu(hub: &mut Hub) {
    worked(hub, "chat/page");
    hub.model.wire.served = Some(vec![PaneKind::Changes]);
    if let Ok(line) = Address::new(Kind::Lines, "src/middleware/rate_limit.rs") {
        let thing = Thing::at(&hub.model, line.part("L18"));
        context::open_in(hub, MAIN, [40.0, 220.0], thing);
    }
}

fn phone_menu(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let page = yd_panes::compact::view(win, hub, cx);
    rune_kit::root(page, context::view(win, hub, cx))
}

fn phone_tools(hub: &mut Hub) {
    recorded_on_phone(hub, TOOLS);
}

fn phone_told(hub: &mut Hub) {
    recorded_on_phone(hub, &told_only());
}

/// The child's ended trail, stored as an ancestor of a later entry, from its start to its end.
const TRAIL: (&str, &str) = (
    r#"{"type":"custom","id":"01a1e61c-8362-773e-9940-806a3b6c5643""#,
    r#""timestamp":1794861990754},"#,
);
/// How the stopped child's updates and trail say it ended.
pub(crate) const EXIT: &str = r#""exit":{"kind":"interrupted"},"#;

/// The stopped child's recording as the owner's session of 2026-12-12 stored `bash50-4`: its
/// updates say it runs and its trail never ends, so only the host's notice says it stopped.
pub(crate) fn told_only() -> String {
    let running = |line: &str| {
        let line = line
            .replace(EXIT, "")
            .replace(r#""error":"interrupted","#, "");
        line.replace(r#""status":"error""#, r#""status":"running""#)
    };
    let lines = STOPPED.lines().map(|line| match line.split_once(TRAIL.0) {
        Some((head, rest)) => {
            let tail = rest.split_once(TRAIL.1).map_or(rest, |(_, tail)| tail);
            format!("{head}{tail}")
        }
        None => running(line),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The mockup's session in a phone's window: its chat, with the command it waits on.
fn phone(hub: &mut Hub) {
    on_phone(hub, "chat/mockup");
}

/// An iPad's window at its full width: the thread list beside the grid, as the phone app's root
/// draws it, in the wide touch tokens and the mockup's session.
fn ipad_wide(hub: &mut Hub) {
    mockup(hub);
    hub.model.tokens = yd_ui::theme::scale::wide(hub.model.tokens.clone(), 1.0);
}

/// Settings beside the chat on an iPad, as the settings scene `of` leaves them.
fn ipad_settings(hub: &mut Hub, of: &'static str) {
    panel_on_phone(hub, PaneKind::Settings, of);
    narrow::set(hub, MAIN, false);
    hub.model.tokens = yd_ui::theme::scale::wide(yd_core::tokens::Tokens::default(), 1.0);
}

fn ipad(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    yd_panes::thread_list::beside(win, hub, cx, "shell.ipad.list")
}

/// The thread list, a phone's home.
fn phone_threads(hub: &mut Hub) {
    phone(hub);
    narrow::edit(hub, MAIN, |one| one.screen = Screen::Threads);
}

/// What a Yi server offers a session, as the owner's phone met it: a model named with its build
/// number, a thinking level, and the three permission modes with yolo picked.
const SERVED: &str = r#"[{"configId":"model","name":"Model","type":"select","currentValue":"deepseek/deepseek-v4.1-flash-1017","options":[{"value":"deepseek/deepseek-v4.1-flash-1017","name":"DeepSeek V4.1 Flash 1017"},{"value":"anthropic/claude-opus-5-5","name":"Claude Opus 5.5"}]},{"configId":"thought_level","name":"Thinking level","type":"select","currentValue":"minimal","options":[{"value":"minimal","name":"minimal"},{"value":"low","name":"low"},{"value":"medium","name":"medium"},{"value":"high","name":"high"}]},{"configId":"mode","name":"Permission mode","type":"select","currentValue":"yolo","options":[{"value":"ask","name":"ask"},{"value":"auto","name":"auto"},{"value":"yolo","name":"yolo"}]}]"#;

/// The phone's chat on the options a real server sends, the composer's row as it reads there.
pub fn phone_composer(hub: &mut Hub) {
    phone(hub);
    let Some(thread) = yd_ui::shown::thread(hub, MAIN).map(|t| t.id.as_str().to_owned()) else {
        return;
    };
    let body = format!(r#""sessionUpdate":"_yi/config","configOptions":{SERVED}"#);
    let update = format!(
        r#"{{"dir":"recv","frame":{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{thread}","update":{{{body}}}}}}}}}"#
    );
    let _ = play(&mut hub.model, &update);
}

/// The bar under the chat, whose approval card offers its four answers: Run, Always, Deny, Never.
fn phone_approval(hub: &mut Hub) {
    on_phone(hub, "chat/four-answers");
}

fn phone_keyboard(hub: &mut Hub) {
    phone(hub);
    narrow::edit(hub, MAIN, |one| one.insets = Some((INSETS, KEYBOARD)));
}

/// All, after Agents and then Trace were opened.
fn phone_all(hub: &mut Hub) {
    phone(hub);
    used(hub, &[PaneKind::Agents, PaneKind::Trace]);
}

/// A host that sends every kind, its chat in front: the bar full, Chat, the three defaults, All.
fn phone_bar(hub: &mut Hub) {
    let thread = built(hub, &BUILT);
    git(hub);
    narrowed(hub, thread);
}

/// The kernel's first cell as a model writes two more lines: the path the owner saw cut at a
/// phone's edge, and `sha256sum` of nothing. Assignments, so its recorded outputs still hold.
pub(crate) fn kernel_read() -> String {
    let path = "\\npath = 'desktop/crates/ui/src/grid_view/view.rs'\\ndigest = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'";
    let first = "print('a warning', file=sys.stderr)";
    let cells = KERNEL.replace(first, &format!("{first}{path}"));
    let one = cells
        .lines()
        .take_while(|line| !line.contains("from IPython.display"));
    one.map(|line| format!("{line}\n")).collect()
}

/// The mockup's uncommitted work on a phone.
fn phone_changes(hub: &mut Hub) {
    phone(hub);
    on(hub, PaneKind::Changes);
    yd_panes::changes::pane::scenes::uncommitted(hub);
}

/// A file fills the phone's window, posed by `pose`.
fn phone_file(hub: &mut Hub, pose: fn(&mut Hub) -> ThreadId) -> Option<PaneId> {
    phone(hub);
    let thread = pose(hub);
    yd_ui::shown::pick(hub, MAIN, thread);
    on(hub, PaneKind::Code)
}

/// [`phone_file`] with the file's menu open under its icon.
fn phone_file_menu(hub: &mut Hub) {
    phone_file(hub, |hub| code::on_phone(hub, false));
    let file = Address::new(Kind::File, "src/middleware/rate_limit.rs");
    if let Ok(file) = file {
        let thing = Thing::at(&hub.model, file);
        context::open_in(hub, MAIN, [300.0, 118.0], thing);
    }
}

/// [`phone_file_menu`] with the file's language server ended.
fn phone_file_failed(hub: &mut Hub) {
    phone_file_menu(hub);
    let why = "rust-analyzer exited with code 1: help: run 'rustup default stable' to download the latest stable release of Rust and set it as your default toolchain.";
    let server = Row::new("server:rust-analyzer")
        .cell("state", Value::Dot(Dot::Fail))
        .text("server", "rust-analyzer")
        .text("language", "Rust")
        .text("status", why);
    step(&mut hub.model, Msg::Feed(LSP, FeedEvent::Upsert(server)));
}

/// [`phone_changes`] with its commit sheet up.
fn phone_commit(hub: &mut Hub) {
    phone(hub);
    if let Some(pane) = on(hub, PaneKind::Changes) {
        yd_panes::changes::pane::scenes::committing(hub, pane);
    }
}

/// The IPython panel on a phone, over [`kernel_read`]'s cells.
fn phone_kernel(hub: &mut Hub) {
    recorded_on_phone(hub, &kernel_read());
    on(hub, PaneKind::IPython);
}

/// [`phone_kernel`] with a second session beside it, the top row's switcher open.
fn phone_switch(hub: &mut Hub) {
    recorded_on_phone(hub, KERNEL);
    let _ = play(&mut hub.model, TOOLS);
    on(hub, PaneKind::IPython);
    narrow::edit(hub, MAIN, |one| one.switching = true);
}

/// The scene `of` of a panel, as a phone draws it: the panel fills the window.
fn panel_on_phone(hub: &mut Hub, kind: PaneKind, of: &'static str) {
    crate::root::blank(hub, MAIN);
    hub.model.wire.host = Some("studio-mac".to_owned());
    let mut scenes = yd_panes::registry::scenes();
    if let Some(scene) = scenes.find(|scene| scene.name == of) {
        (scene.setup)(hub);
    }
    let thread = hub.model.wire.threads.keys().next().cloned();
    narrowed(hub, thread);
    if let Some(pane) = on(hub, kind) {
        hub.panes.adopt(SCENE_PANE, pane);
    }
}

/// The panel of `kind` fills the phone's window.
fn on(hub: &mut Hub, kind: PaneKind) -> Option<PaneId> {
    used(hub, &[kind]);
    let panes = &hub.model.grid.panes;
    let book = panes.iter().find(|pane| pane.kind == kind);
    let book = book.map(|pane| pane.id);
    if let Some(grips) = hub.panes.get_mut::<yd_ui::grid_view::view::Grips>(None) {
        let mut grip = grips.of(MAIN);
        book.into_iter().for_each(|book| grip.go(book));
        grips.set(MAIN, grip);
    }
    narrow::set(hub, MAIN, true);
    narrow::edit(hub, MAIN, |one| one.screen = Screen::Pane);
    book
}

/// All with every pane of Everything fed, as a host that sends each kind would leave it.
fn phone_all_fed(hub: &mut Hub) {
    let thread = built(hub, &BUILT);
    git(hub);
    narrowed(hub, thread);
    used(hub, &[PaneKind::Changes, PaneKind::Files]);
}

/// Opens each of `kinds` as a press on its tile would have, then shows All.
fn used(hub: &mut Hub, kinds: &[PaneKind]) {
    for kind in kinds {
        let (window, kind) = (MAIN, *kind);
        step(&mut hub.model, Msg::Grid(GridMsg::Open { window, kind }));
    }
    narrow::set(hub, MAIN, true);
    narrow::edit(hub, MAIN, |one| one.screen = Screen::All);
}

/// The repositories' rows, beside whatever changes the feed already holds.
fn git(hub: &mut Hub) {
    let feed = yd_sources::git::FEED;
    for row in repositories() {
        step(&mut hub.model, Msg::Feed(feed, FeedEvent::Upsert(row)));
    }
    step(
        &mut hub.model,
        Msg::Feed(feed, FeedEvent::Status(FeedStatus::Live)),
    );
}

/// [`CACHED`] shown, with its repository reporting two changed paths.
fn cached(hub: &mut Hub) {
    played(hub, CACHED);
    git(hub);
    let feed = yd_sources::git::FEED;
    for path in ["src/reader.rs", "notes.md"] {
        let row = Row::new(format!("change:{path}")).text("path", path);
        step(&mut hub.model, Msg::Feed(feed, FeedEvent::Upsert(row)));
    }
    // Incident: a re-recording gave the thread a new id, and a written one then showed none.
    let made = CACHED.split("\"sessionId\": \"").nth(1);
    let id = made
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default();
    yd_ui::shown::pick(hub, MAIN, ThreadId::new(id));
}

/// The mockup with two threads of two projects pinned, as Yi's list would name them.
fn pinned(hub: &mut Hub) {
    mockup(hub);
    let pins = [("rotate-the-deploy-keys", 1), ("tidy-ci-cache-keys", 2)];
    for (id, order) in pins {
        if let Some(thread) = hub.model.wire.threads.get_mut(&ThreadId::new(id)) {
            thread.pinned = Some(Millis(NOW.0.saturating_add(order)));
        }
    }
    yd_ui::shown::pick(hub, MAIN, ThreadId::new(SHOWN));
}

/// New chat asked for over the mockup's threads: the home view the sidebar's New chat opens.
fn new_chat(hub: &mut Hub) {
    mockup(hub);
    let checkouts = [
        ("rate-limit-uploads", "~/atlas-api"),
        ("fix-retry-header", "~/atlas-api-retry"),
    ];
    for (branch, path) in checkouts {
        let row = Row::new(["checkout:", branch].concat()).text("path", path);
        step(
            &mut hub.model,
            Msg::Feed(yd_sources::git::FEED, FeedEvent::Upsert(row)),
        );
    }
    yd_ui::shown::start_in(hub, MAIN);
}

fn hidden(hub: &mut Hub) {
    mockup(hub);
    change(hub, MAIN, |shell| shell.hidden = true);
}

fn just_chat(hub: &mut Hub) {
    mockup(hub);
    let show = GridMsg::Show {
        window: MAIN,
        saved: JUST_CHAT,
    };
    step(&mut hub.model, Msg::Grid(show));
}

/// Review picked in a session whose only change is a diff: Changes in its Review place beside
/// the chat, and Files and the terminal waiting with no hole where they will go.
fn places(hub: &mut Hub) {
    mockup(hub);
    let mut scenes = yd_panes::registry::scenes();
    if let Some(scene) = scenes.find(|scene| scene.name == "changes/mockup") {
        (scene.setup)(hub);
    }
    let (window, saved) = (MAIN, "review");
    step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
}

/// The mockup's first frame: the sidebar, the bars, and every pane of Everything in the
/// state its own `<slug>/mockup` scene builds, moved from the scene's pane to the grid's.
fn everything(hub: &mut Hub) {
    built(hub, &BUILT);
    git(hub);
}

/// Each of `panes` in the state its scene builds, then the shell's threads round the chat's,
/// which is returned.
fn built(hub: &mut Hub, panes: &[(PaneKind, &str)]) -> Option<ThreadId> {
    for &(kind, name) in panes {
        let mut scenes = yd_panes::registry::scenes();
        if let Some(scene) = scenes.find(|scene| scene.name == name) {
            (scene.setup)(hub);
        }
        let panes = hub.model.grid.panes.iter();
        let placed = panes
            .clone()
            .find(|pane| pane.kind == kind)
            .map(|pane| pane.id);
        if let Some(pane) = placed {
            hub.panes.adopt(SCENE_PANE, pane);
        }
    }
    // The shell's recording, aimed at the thread the chat's scene made. What that scene
    // already holds stays out: the reconnect, the replay, a third ask and its sixth agent.
    let listed = hub.model.wire.listed();
    let thread = listed.first().map(|thread| thread.id.clone())?;
    let skipped = [
        "\"method\":\"initialize\"",
        "\"_yi/replay\"",
        "session/request_permission",
        "\"id\":\"agent-6\"",
    ];
    let lines = MOCKUP
        .lines()
        .filter(|line| !skipped.iter().any(|part| line.contains(part)));
    let shell = lines.collect::<Vec<_>>().join("\n");
    played(hub, &shell.replace(SHOWN, thread.as_str()));
    Some(thread)
}

/// The parent's chat and its child's, side by side, as Open Agent Chat shows them.
fn child_chat(hub: &mut Hub) {
    if play(&mut hub.model, ASKS).is_err() {
        return;
    }
    let shown = hub
        .model
        .wire
        .listed()
        .first()
        .map(|thread| thread.id.clone());
    let Some(thread) = shown else {
        return;
    };
    let show = GridMsg::Show {
        window: MAIN,
        saved: yd_core::grid::saved::BLANK.slug,
    };
    step(&mut hub.model, Msg::Grid(show));
    let agent = yd_core::ids::AgentId::new("sub-655c3f0b");
    if let Ok(thing) = yd_core::reduce::step::commands::child_address(&thread, &agent) {
        let (window, kind) = (MAIN, PaneKind::Chat);
        let about = GridMsg::About {
            window,
            kind,
            thing,
        };
        step(&mut hub.model, Msg::Grid(about));
    }
    yd_ui::shown::pick(hub, MAIN, thread);
}

/// A chat that changed a file with no panel open: "Changes 1" over the message box.
fn made(hub: &mut Hub) {
    played(hub, TOOLS);
    crate::root::blank(hub, MAIN);
}

/// A first window's chat alone, wider than its column, with the command it ran opened.
fn reading(hub: &mut Hub) {
    played(hub, ALLOWED);
    crate::root::blank(hub, MAIN);
    let grid = &hub.model.grid;
    let docked = grid.window(MAIN).map(|window| window.layout.docked());
    let chat = docked
        .into_iter()
        .flatten()
        .map(|(pane, _)| pane)
        .find(|pane| grid.kind(*pane) == Some(PaneKind::Chat));
    let state = hub.panes.get_mut::<yd_panes::chat::pane::Chat>(chat);
    if let Some(state) = state.filter(|_| chat.is_some()) {
        state.steps.push(yd_core::reduce::turns::CallId::new("c1"));
    }
}

/// The Panes panel open over Everything, with one layout of the person's own kept.
fn panes(hub: &mut Hub) {
    everything(hub);
    let name = "Writing".to_owned();
    step(
        &mut hub.model,
        Msg::Grid(GridMsg::Keep { window: MAIN, name }),
    );
    let show = GridMsg::Show {
        window: MAIN,
        saved: "everything",
    };
    step(&mut hub.model, Msg::Grid(show));
    if let Some(grips) = hub.panes.get_mut::<Grips>(None) {
        let open = Grip {
            picking: true,
            ..grips.of(MAIN)
        };
        grips.set(MAIN, open);
    }
}

/// A file dragged out of the Files pane, held over the middle of the terminal: the point is
/// in the grid's own points, as a window of the scenes' size draws Everything.
fn carrying(hub: &mut Hub) {
    everything(hub);
    let grid = &hub.model.grid;
    let files = grid.panes.iter().find(|pane| pane.kind == PaneKind::Files);
    let thing = Address::new(Kind::File, "src/main.rs");
    let (Some(from), Ok(thing)) = (files.map(|pane| pane.id), thing) else {
        return;
    };
    let at = Point { x: 676.0, y: 560.0 };
    if let Some(hands) = hub.panes.get_mut::<Hands>(None) {
        hands.0.insert(MAIN, Carried { thing, from, at });
    }
}

/// The model pointed at a file while the person was typing: a tab with a dot behind the
/// viewer, and the step in chat that offers to show it.
fn pointed(hub: &mut Hub) {
    everything(hub);
    let shown = yd_ui::shown::thread(hub, MAIN).map(|thread| (thread.id.clone(), thread.sync));
    let Some((thread, sync)) = shown else {
        return;
    };
    let seq = match sync {
        yd_core::wire::replay::Sync::Live(Some(last)) => last.saturating_add(1),
        _ => 0,
    };
    let id = thread.as_str();
    let event = |seq: u64, event: String| {
        format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{id}","update":{{"sessionUpdate":"_yi/event","seq":{seq},"event":{event}}}}}}}"#
        )
    };
    let address = "src/routes/sessions.rs:12";
    let said = "Added as a tab; the user was not interrupted. The user is busy; it waits as a tab.";
    let args = format!(r#"{{"address":"{address}","strength":"front"}}"#);
    // The answer the scene left streaming ends with the call, as a model's message does.
    let message = format!(
        r#"{{"role":"assistant","content":[{{"type":"text","text":"Here is where a session is made."}},{{"type":"toolCall","id":"show-1","name":"show","arguments":{args}}}],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-5-5","usage":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}},"stopReason":"stop","timestamp":0}}"#
    );
    let lines = [
        event(
            seq,
            format!(r#"{{"type":"message_end","message":{message}}}"#),
        ),
        event(
            seq.saturating_add(1),
            format!(
                r#"{{"type":"tool_execution_start","toolCallId":"show-1","toolName":"show","args":{args}}}"#
            ),
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":"show_1","method":"_yi/show","params":{{"sessionId":"{id}","address":"{address}","cwd":"","strength":"front"}}}}"#
        ),
        event(
            seq.saturating_add(2),
            format!(
                r#"{{"type":"tool_execution_end","toolCallId":"show-1","toolName":"show","result":{{"content":[{{"type":"text","text":"{said}"}}],"details":{{}}}},"isError":false}}"#
            ),
        ),
    ];
    // The window's first poll tells the grid its session; the ask comes before it here.
    hub.model.grid.shows.insert(MAIN, thread.clone());
    hub.model.acted = true;
    for line in lines {
        step(
            &mut hub.model,
            Msg::Wire(yd_core::wire::event::WireEvent::Line(line)),
        );
    }
}

/// Connected, with no threads yet.
fn empty(hub: &mut Hub) {
    played(hub, EMPTY);
}
