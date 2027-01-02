//! Chat pane: the conversation, the approval card and the composer.

pub(crate) mod acts;
pub mod agents;
mod anchor;
pub mod child;
pub mod environment;
mod finder;
mod made;
pub mod moves;
pub(crate) mod scenes;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod tree;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{
    Cx, El, GrowthSpec, ScrollPos, ScrollSource, ScrollSpec, Shadow, Tx, col, el, row, spacer,
};
use yd_core::command::table::Target;
use yd_core::ids::{CommandId, PaneId, SettingKey, ThreadId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::threads::{Run as State, Thread};
use yd_core::reduce::turns::CallId;
use yd_core::settings::schema::{Choice, Control, Setting, SettingValue, Store, choice};
use yd_core::settings::store::SettingsMsg;
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::grid_view::view::alone;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, Scene, Stage};
use yd_ui::theme::look::{colour, stamp};
use yd_ui::theme::scale::{POPOVER, RING_MENU};
use yd_ui::win::{Hub, Win};

use crate::chat::approval::{Card, queue};
use crate::chat::composer::{
    Composer, Form, Send, again, back, drawn, limits, lists, refused, secret, watching,
};
use crate::chat::messages::{Budget, Frame, count};
use crate::chat_doc::view::WIDTH;
use yd_ui::states::status::{Status, bar, view as state};

use crate::copy::empty::{SERVER, THREADLESS, down, threadless};
use crate::copy::labels;

pub use anchor::Anchor;

/// What the pane itself does: a message's own rows, and its environment column.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    acts::carry(win, tx, command, target) || environment::carry(win, tx, command, target)
}

/// Steps what the pane shows for a moment only: the word a copy is answered with, and an edited
/// message on its way.
pub fn tick(win: &mut Win, tx: &mut Tx) -> bool {
    crate::chat::composer::secret::forget(win);
    crate::chat::composer::image::sweep(win);
    acts::tick(win, tx) | again::tick(win) | back::tick(win)
}

/// What one chat pane remembers: the ask it has up and where it is read. The thread it
/// shows is its window's (`yd_ui::shown`), which also opens and closes it on the wire.
#[derive(Debug, Default)]
pub struct Chat {
    /// Which waiting ask of the thread the card shows, counted from the oldest.
    pub pick: usize,
    /// The reader scrolled up, so the conversation does not follow its tail.
    pub away: bool,
    /// Where the reader last scrolled to, in points, set by their own input: what a pane that was
    /// drawn again from nothing (a window crossing the grid's floor) is scrolled back to.
    pub read: Rc<Cell<f32>>,
    /// A finger moved the conversation since [`put_away`] last looked.
    pub dragged: Rc<Cell<bool>>,
    /// The conversation is about to be drawn again from nothing: its first layout scrolls it back
    /// to `read` instead of opening on its newest line.
    pub rewind: Rc<Cell<bool>>,
    /// The row the reader has at the top, which a redraw from nothing brings back to the top.
    pub anchor: Anchor,
    /// Earlier turns the reader folded to their one line, by number.
    pub folded: Vec<u32>,
    /// The message a tap showed the line of, on a phone.
    pub revealed: Option<usize>,
    /// Steps opened in place to show their whole command and what it printed.
    pub steps: Vec<CallId>,
    /// Finished plan steps opened in place to show the rows under them, by their row's key.
    pub plans: Vec<String>,
    /// Lines over the composer opened to their tables, and rows opened in those, by key.
    pub resting: Vec<String>,
    /// The thread whose waiting card last had the keyboard handed to it; a layout that moves
    /// the pane does not hand it again.
    pub held: Option<ThreadId>,
    /// The session tree over the composer, while it is open.
    pub tree: Option<tree::Open>,
    /// When Esc was last pressed in the empty composer: a second soon after opens the tree.
    pub esc: Option<std::time::Instant>,
    /// Answers picked on the question card, by the `ask_user` call they answer, until the last.
    pub answers: Vec<(CallId, String)>,
    /// The answers gone back over, shown on their question until it is answered again.
    pub earlier: Vec<(CallId, String)>,
    /// The bytes of drawn words this pane keeps before it draws the tail and says so.
    pub budget: Budget,
    /// The reader lifted the pane's byte budget: every message of the thread is drawn here.
    pub every: bool,
    /// The ask and the question drawn over the box.
    pub seen: crate::chat::read::All,
}

/// How much of a turn is drawn, as the terminal's transcript modes: collapsed is a line a run of
/// work, compact a line a thought and a step, reasoning opens the thoughts, verbose all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum View {
    Collapsed,
    #[default]
    Compact,
    Reasoning,
    Verbose,
}

impl View {
    pub const ALL: [View; 4] = [
        View::Collapsed,
        View::Compact,
        View::Reasoning,
        View::Verbose,
    ];

    /// The view in force: the setting, in every chat of the app.
    pub fn of(hub: &Hub) -> View {
        match hub.model.settings.value(VIEW) {
            Some(SettingValue::Text(slug)) => View::from_slug(slug).unwrap_or_default(),
            _ => View::default(),
        }
    }

    /// Makes it the view until one is chosen: a phone's is not a Mac's.
    pub fn first(self, hub: &mut Hub) {
        let rows = &mut hub.model.settings.rows;
        if !rows.iter().any(|row| row.key == VIEW_ROW.key) {
            rows.push(VIEW_ROW);
        }
        for row in rows.iter_mut().filter(|row| row.key == VIEW_ROW.key) {
            row.default = Some(self.value());
        }
    }

    /// Puts the view in force in every chat, and keeps it in the settings file.
    pub fn choose(self, win: &mut Win) {
        let Ok(mut hub) = win.hub.try_borrow_mut() else {
            return;
        };
        let key = SettingKey::fixed(VIEW);
        let set = SettingsMsg::Set(key.clone(), Some(self.value()));
        step(&mut hub.model, Msg::Settings(set));
        // A failed write keeps the choice for this run; Settings says why the file failed.
        let _ = crate::settings::pane::file::keep(&mut hub, &key);
        // A run left open is no row of another view, and would keep its tail from being followed.
        let panes: Vec<PaneId> = hub.model.grid.panes.iter().map(|pane| pane.id).collect();
        for pane in panes {
            if let Some(chat) = hub.panes.get_mut::<Chat>(Some(pane)) {
                let run = |id: &CallId| {
                    ["work.", "trail."]
                        .iter()
                        .any(|of| id.as_str().starts_with(of))
                };
                chat.steps.retain(|id| !run(id));
            }
        }
    }

    /// The view as its setting holds it.
    pub fn value(self) -> SettingValue {
        SettingValue::Text(Cow::Borrowed(self.slug()))
    }

    pub fn name(self) -> &'static str {
        match self {
            View::Collapsed => "Collapsed",
            View::Compact => "Compact",
            View::Reasoning => "Reasoning",
            View::Verbose => "Verbose",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            View::Collapsed => "collapsed",
            View::Compact => "compact",
            View::Reasoning => "reasoning",
            View::Verbose => "verbose",
        }
    }

    pub fn from_slug(slug: &str) -> Option<View> {
        View::ALL.into_iter().find(|view| view.slug() == slug)
    }

    /// Whether a thought, or else a step, is drawn open before the reader presses it.
    pub fn opens(self, thought: bool) -> bool {
        match self {
            View::Collapsed | View::Compact => false,
            View::Reasoning => thought,
            View::Verbose => true,
        }
    }
}

/// Points a pane keeps clear at each side of its messages.
const MARGIN: f32 = 8.0;

/// Which [`View`] is in force: compact on a Mac, collapsed on a phone, whose app says so.
pub const VIEW: &str = "chat.view";
const VIEWS: [Choice; 4] = [
    choice("Collapsed", "collapsed"),
    choice("Compact", "compact"),
    choice("Reasoning", "reasoning"),
    choice("Verbose", "verbose"),
];
pub const VIEW_ROW: Setting = Setting {
    key: SettingKey::fixed(VIEW),
    group: Cow::Borrowed("Chat"),
    name: Cow::Borrowed("Steps"),
    description: Cow::Borrowed(
        "Collapsed shows a run of work as one line, Compact a line a step, Reasoning opens the \
         thoughts, Verbose opens everything.",
    ),
    control: Control::Select(Cow::Borrowed(&VIEWS)),
    store: Store::App,
    default: Some(SettingValue::Text(Cow::Borrowed("compact"))),
    value: None,
};

/// Points a turn not yet laid out is taken to be, until it scrolls near and is measured.
const TURN_HEIGHT: f32 = 240.0;

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Chat,
    view,
    scenes: &[
        Scene {
            name: "chat/mockup",
            stage: Stage::View(framed),
            setup: scenes::mockup,
        },
        Scene {
            name: "chat/four-answers",
            stage: Stage::View(framed),
            setup: scenes::four_answers,
        },
        Scene {
            name: "chat/streaming",
            stage: Stage::View(framed),
            setup: scenes::streaming,
        },
        Scene {
            name: "chat/approval-allowed",
            stage: Stage::View(framed),
            setup: scenes::allowed,
        },
        Scene {
            name: "chat/page",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::page,
        },
        Scene {
            name: "chat/work-going",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::going,
        },
        Scene {
            name: "chat/work-trail",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::trail,
        },
        Scene {
            name: "chat/work-trail-thinking",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::trail_thinking,
        },
        Scene {
            name: "chat/work-done",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::done,
        },
        Scene {
            name: "chat/work-open",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::open,
        },
        Scene {
            name: "chat/work-rows",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::work::rows,
        },
        Scene {
            name: "chat/tools-open",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::tools,
        },
        Scene {
            name: "chat/plan-steps",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::planned,
        },
        Scene {
            name: "chat/plan-step-in-hand",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::planning,
        },
        Scene {
            name: "chat/plan-made",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_made,
        },
        Scene {
            name: "chat/plan-needs-you",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_needs_you,
        },
        Scene {
            name: "chat/plan-refused",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_refused,
        },
        Scene {
            name: "chat/plan-finished",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_finished,
        },
        Scene {
            name: "chat/plan-dropped",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_dropped,
        },
        Scene {
            name: "chat/plan-swamped",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_swamped,
        },
        Scene {
            name: "chat/plan-groups",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::plan_groups,
        },
        Scene {
            name: "chat/spec-new",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::spec_new,
        },
        Scene {
            name: "chat/spec-missing",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::spec_missing,
        },
        Scene {
            name: "chat/spec-stale",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::spec_stale,
        },
        Scene {
            name: "chat/spec-met",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::spec_met,
        },
        Scene {
            name: "chat/notices",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::notices,
        },
        Scene {
            name: "chat/notices-open",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::notices_open,
        },
        Scene {
            name: "chat/waits",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::waits,
        },
        Scene {
            name: "chat/approval-queue",
            stage: Stage::View(framed),
            setup: scenes::queue,
        },
        Scene {
            name: "chat/environment",
            stage: Stage::Pane(PaneKind::Chat),
            setup: environment::scene,
        },
        Scene {
            name: "chat/agents-one",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::agents::one,
        },
        Scene {
            name: "chat/agents-five",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::agents::five,
        },
        Scene {
            name: "chat/agents-fifty",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::agents::fifty,
        },
        Scene {
            name: "chat/agents-swarm",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::agents::swarm_128,
        },
        Scene {
            name: "chat/asked",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::asked,
        },
        Scene {
            name: "chat/answered",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::answered,
        },
        Scene {
            name: "chat/empty",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::empty,
        },
        Scene {
            name: "chat/thought",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::thought,
        },
        Scene {
            name: "chat/thinking",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::thinking,
        },
        Scene {
            name: "chat/thought-open",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::thought_open,
        },
        Scene {
            name: "chat/esc-once",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::esc_once,
        },
        Scene {
            name: "chat/slash-menu",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::slash_menu,
        },
        Scene {
            name: "chat/copied",
            stage: Stage::View(framed),
            setup: acts::scene,
        },
        Scene {
            name: "chat/again",
            stage: Stage::View(framed),
            setup: again::scene,
        },
        Scene {
            name: "chat/back",
            stage: Stage::View(framed),
            setup: back::scene,
        },
        Scene {
            name: "chat/skills",
            stage: Stage::View(framed),
            setup: lists::scene,
        },
        Scene {
            name: "chat/limits",
            stage: Stage::View(framed),
            setup: limits::scene,
        },
        Scene {
            name: "chat/watching",
            stage: Stage::View(framed),
            setup: watching::scene,
        },
        Scene {
            name: "chat/secret",
            stage: Stage::View(framed),
            setup: secret::scene,
        },
        Scene {
            name: "chat/queued",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::composer::queued,
        },
        Scene {
            name: "chat/tree",
            stage: Stage::Pane(PaneKind::Chat),
            setup: tree::scene,
        },
        Scene {
            name: "chat/plantree",
            stage: Stage::Pane(PaneKind::Chat),
            setup: tree::plan_scene,
        },
        Scene {
            name: "chat/emoji-list",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::emoji_list,
        },
        Scene {
            name: "chat/suggestion",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::suggested,
        },
        Scene {
            name: "chat/recap",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::recapped,
        },
        Scene {
            name: "chat/rewrite",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::rewrite,
        },
        Scene {
            name: "chat/history-search",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::composer::history_search,
        },
        Scene {
            name: "chat/paste-folded",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::composer::paste_folded,
        },
        Scene {
            name: "chat/image-pasted",
            stage: Stage::Pane(PaneKind::Chat),
            setup: scenes::composer::image_pasted,
        },
        Scene {
            name: "context-tray/mockup",
            stage: Stage::View(with_tray),
            setup: |hub| {
                scenes::mockup(hub);
                yd_ui::overlay::boxes::attach_mockup(hub);
            },
        },
    ],
    commands: &[
        child::COMMAND,
        environment::COMMAND,
        moves::COMMANDS[0],
        moves::COMMANDS[1],
        moves::COMMANDS[2],
        moves::COMMANDS[3],
    ],
    settings: &[environment::ROW, VIEW_ROW],
    tabs: Some(tab),
    on_tab: None,
    finder: Some(Finder::Keyed(finder::thing_at)),
};

/// The thread pane `pane` shows: the one its window shows.
pub(crate) fn shown(hub: &Hub, pane: PaneId) -> Option<&Thread> {
    yd_ui::shown::of_pane(hub, pane)
}

/// The session a draft in `pane` is for. Incident: New chat's was taken for the newest session's,
/// so words typed before the host answered were gone once it named another.
pub(crate) fn writes_to(hub: &Hub, pane: PaneId) -> Option<ThreadId> {
    let of = shown(hub, pane).filter(|_| pane != SCENE_PANE);
    of.map(|thread| thread.id.clone())
}

/// The pane's one tab, with the shown thread's turn, context and cost as its meta; a child's
/// pane names the child and says its state.
fn tab(pane: &PaneCx<'_>) -> Tabs {
    let mut tab = Tab {
        meta: pane.thread().map(meta).unwrap_or_default(),
        ..Tab::of(PaneKind::Chat)
    };
    if let Some(bound) = child::bound(pane.hub, pane.pane) {
        let thread = pane.model().wire.threads.get(&bound.thread);
        (tab.title, tab.meta) = thread.map(|t| child::tab(t, &bound)).unwrap_or_default();
    }
    Tabs {
        tabs: vec![tab],
        tool: Some(environment::tool(pane)),
        ..Tabs::default()
    }
}

/// The pane's meta text for its tab bar: turn, context used, cost (record 3.4.2).
pub fn meta(thread: &Thread) -> String {
    let turns = thread.transcript.turns().len();
    if thread.unreported() {
        return format!("turn {turns} · no usage reported");
    }
    let cost = format!("${:.2}", thread.cost());
    match thread.usage.used.0 {
        0 => format!("turn {turns} · {cost}"),
        used => format!("turn {turns} · {} · {cost}", count(used)),
    }
}

/// Asks every scrolled-up conversation to open where its reader left it when next drawn anew:
/// at the row they had at the top, or at the offset in points when that row is not drawn.
pub fn rewind(hub: &Hub) {
    for pane in &hub.model.grid.panes {
        let kept = hub.panes.get::<Chat>(Some(pane.id));
        if let Some(chat) = kept.filter(|chat| chat.away && pane.kind == PaneKind::Chat) {
            chat.rewind.set(true);
            chat.anchor.rewind();
        }
    }
}

pub(crate) fn chat_mut(win: &mut Win, pane: PaneId, change: impl FnOnce(&mut Chat)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(chat) = hub.panes.get_mut::<Chat>(Some(pane))
    {
        change(chat);
    }
}

/// Opens the step, run of notices or thought `id` in place, or folds it again.
pub(crate) fn toggle(win: &mut Win, pane: PaneId, id: &CallId) {
    chat_mut(win, pane, |chat| {
        match chat.steps.iter().position(|step| step == id) {
            Some(at) => {
                chat.steps.remove(at);
            }
            None => chat.steps.push(id.clone()),
        }
    });
}

/// Puts a phone's keyboard away once a finger drags the conversation, as every iOS chat does. The
/// scroll's own handler hears no [`Tx`], so the phone's poll asks.
pub fn put_away(win: &Win, tx: &mut Tx) {
    let typing = win.edits.values().any(|edit| edit.focused);
    let moved = win.hub.try_borrow().is_ok_and(|hub| {
        let pane = hub.model.grid.fills(win.window);
        let chat = pane.and_then(|pane| hub.panes.get::<Chat>(Some(pane)));
        chat.is_some_and(|chat| chat.dragged.replace(false))
    });
    if typing && moved {
        tx.blur();
    }
}

/// `conversation`, scrolled as `place`, with the way back to its newest line floating on its foot
/// once the reader scrolled `away`: a row of its own moved the text and the box as it came and went.
pub(crate) fn jump(
    tokens: &Tokens,
    key: &str,
    id: PaneId,
    place: String,
    away: bool,
    conversation: El,
) -> El {
    let back = away.then(|| {
        let chip = chip(tokens, Chip::Plain, labels::JUMP_TO_LATEST, None, false)
            .key(format!("{key}.jump"))
            .fill(colour(POPOVER.of(tokens)))
            .box_shadow(Shadow {
                spread: 1.0,
                color: colour(RING_MENU.of(tokens)),
                ..Shadow::default()
            })
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                tx.scroll_to_bottom(place.clone());
                chat_mut(win, id, |chat| chat.away = false);
            });
        row()
            .key(format!("{key}.back"))
            .pin(Some(0.0), None, Some(0.0), Some(6.0))
            .justify_center()
            .child(chip)
    });
    col()
        .key(format!("{key}.read"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(conversation)
        .children(back)
}

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Chat);
    crate::chat::pace::still(cx.is_reduced_motion());
    let tokens = pane.tokens();
    let model = pane.model();
    let id = pane.pane;
    let bound = child::bound(pane.hub, id);
    let bound = bound.as_ref();
    let thread = match bound {
        Some(bound) => model.wire.threads.get(&bound.thread),
        None => shown(pane.hub, id),
    };
    let agent = bound
        .zip(thread)
        .and_then(|(bound, t)| child::agent(t, bound));
    let chat = pane.state::<Chat>();
    let running = match (bound, agent) {
        (Some(_), agent) => agent.is_some_and(|agent| agent.ended().is_none()),
        (None, _) => thread.is_some_and(|t| matches!(t.state, State::Running | State::NeedsYou)),
    };
    let (mut waiting, pick) = match thread {
        Some(thread) => queue(&model.wire.asks, thread, chat.map_or(0, |chat| chat.pick)),
        None => (Vec::new(), 0),
    };
    if bound.is_some() {
        waiting.retain(|ask| agent.is_some_and(|agent| child::asked(agent, ask)));
    }
    let pick = pick.min(waiting.len().saturating_sub(1));
    let sending: Vec<&str> = thread
        .filter(|_| bound.is_none())
        .map(|t| model.wire.sending(&t.id).collect())
        .unwrap_or_default();
    let folded = chat.map(|chat| chat.folded.as_slice()).unwrap_or_default();
    let transcript = match (bound, thread) {
        (Some(_), _) => agent
            .filter(|agent| !agent.gone)
            .map(|agent| &agent.transcript),
        (None, thread) => thread.map(|thread| &thread.transcript),
    };
    let steps = chat.map(|chat| chat.steps.as_slice()).unwrap_or_default();
    let plans = chat.map(|chat| chat.plans.as_slice()).unwrap_or_default();
    let fallback = crate::live_page::Page::default();
    let page = pane.focused.then(|| {
        let kept = pane.hub.panes.get::<crate::live_page::Page>(None);
        &kept.unwrap_or(&fallback).screen
    });
    let live = transcript.and_then(crate::live_page::newest_fence);
    let orb = running && bound.is_none() && crate::chat::orb::up(pane.hub, id, cx);
    let items = match (thread, transcript) {
        (Some(thread), Some(transcript)) => Frame {
            key: &key,
            pane: id,
            folded,
            folder: yd_ui::shown::works_in(pane.hub, thread),
            steps,
            view: View::of(pane.hub),
            plans,
            sending: &sending,
            tokens,
            thread,
            transcript,
            now: model.now,
            held: !waiting.is_empty(),
            moving: running && !cx.is_reduced_motion(),
            running,
            orb,
            every: chat.is_some_and(|chat| chat.every),
            budget: chat.map(|chat| chat.budget).unwrap_or_default(),
            local: model.local_time,
            stamp: stamp(tokens),
            names: RefCell::default(),
            page,
            live,
            asked: agents::Asked::of(pane),
            plan_calls: crate::chat::plan::Plans::default(),
            anchor: chat.map(|chat| &chat.anchor),
            touch: yd_ui::theme::scale::HIT.of(tokens) > 0.0,
            revealed: chat.and_then(|chat| chat.revealed),
            copied: acts::copied(pane.hub),
            busy: bound.is_none().then(|| model.wire.busy(&thread.id)),
            changes: yd_ui::theme::scale::HIT.of(tokens) > 0.0
                && model
                    .grid
                    .home_of(id)
                    .is_some_and(|window| crate::has::shows(pane.hub, window, PaneKind::Changes)),
        }
        .conversation(),
        (Some(_), None) => vec![child::missing(&key, tokens, agent)],
        (None, _) => {
            let (status, words) = threadless(pane).unwrap_or((Status::Empty, &THREADLESS));
            vec![state(pane, &key, &status, words).py(24.0)]
        }
    };
    let place = format!("{key}.conversation");
    let follow = place.clone();
    let read = chat.map_or_else(Rc::default, |chat| Rc::clone(&chat.read));
    let dragged = chat.map_or_else(Rc::default, |chat| Rc::clone(&chat.dragged));
    let rewind = chat.map_or_else(Rc::default, |chat| Rc::clone(&chat.rewind));
    let back = (place.clone(), Rc::clone(&read));
    let anchor = chat.map(|chat| chat.anchor.clone()).unwrap_or_default();
    let (reader, timeline) = (anchor.clone(), anchor.clone());
    let zoom = yd_ui::theme::scale::zoom(tokens);
    let revealed = chat.is_some_and(|chat| chat.revealed.is_some());
    let mut conversation = col()
        .key(place.clone())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // Invariant: while a step is open the pane does not follow its tail, so it opens down.
        .scroll(ScrollSpec {
            stick_bottom: chat.is_none_or(|chat| chat.steps.is_empty() && chat.plans.is_empty()),
        })
        .on_at_bottom(move |win: &mut Win, at_tail| chat_mut(win, id, |chat| chat.away = !at_tail))
        .on_layout_tx(move |_: &mut Win, [_, y, _, _], tx: &mut Tx| {
            anchor.place(y, zoom);
            if rewind.replace(false) {
                tx.scroll_to_y(back.0.clone(), back.1.get());
                anchor.restore(tx);
            }
        })
        .on_scroll_offset(move |at: ScrollPos| {
            if matches!(at.source, ScrollSource::Direct | ScrollSource::Momentum) {
                read.set(at.offset[1]);
                reader.read();
            }
            if at.source == ScrollSource::Direct {
                dragged.set(true);
            }
        })
        // The framework's timeline: a row that grows glides, and the pinned tail follows it.
        .child(
            timeline
                .timeline(reading(col()))
                .key(format!("{key}.timeline"))
                .py(6.0)
                .gap(crate::chat::messages::GAP)
                .growth(GrowthSpec::default())
                .virtualize(TURN_HEIGHT)
                .children(items),
        );
    conversation = yd_ui::theme::scale::soft_edges(tokens, conversation);
    // A tap off the message whose line is shown hides the line, as one on the message does.
    if revealed {
        conversation = conversation
            .on_press(move |win: &mut Win| chat_mut(win, id, |chat| chat.revealed = None));
    }
    let away = chat.is_some_and(|chat| chat.away);
    let conversation = jump(tokens, &key, id, follow, away, conversation);
    // A far host that has not answered is shown read only: nothing typed or chosen here
    // could be sent, and none is kept to send later.
    let offline = model.wire.offline();
    let card = thread.filter(|_| !offline).and_then(|thread| {
        Card {
            key: &key,
            pane: id,
            tokens,
            thread,
            now: model.now,
            wide: false,
        }
        .view(&waiting, pick)
    });
    let head = bound.zip(thread).map(|(bound, thread)| {
        let header = child::header(pane, &key, thread, agent);
        col()
            .w_full()
            .child(header)
            .children(child::replay(&key, thread, bound))
    });
    // The thread's own plan, above its composer; a child agent's pane shows the child alone.
    let pinned = thread.filter(|_| bound.is_none());
    let goal = pinned.and_then(|thread| crate::chat::plan::goal(tokens, &key, thread));
    let question = pinned.filter(|_| !offline);
    let question =
        question.and_then(|thread| crate::chat::question::card(tokens, &key, id, thread, chat));
    let resting = pinned.map(|thread| crate::chat::plan::resting(pane, &key, thread));
    let opened = chat
        .and_then(|chat| chat.tree.as_ref())
        .filter(|_| bound.is_none());
    let tree = thread
        .zip(opened)
        .map(|(thread, open)| tree::view(tokens, &key, id, thread, open));
    let (over, foot) = match (bound, offline) {
        (_, true) => (Default::default(), None),
        (Some(bound), false) => (
            Default::default(),
            Some(child::foot(pane, &key, bound, agent)),
        ),
        (None, false) => {
            let composer = composer(pane, &key, thread);
            ((composer.over(), composer.list()), Some(composer.under()))
        }
    };
    let own = thread.filter(|_| bound.is_none());
    let orb = own.and_then(|thread| crate::chat::orb::pinned(pane.hub, &key, (id, thread), cx));
    let tint = if pane.focused {
        tokens.glass_pane_focus
    } else {
        tokens.glass_pane
    };
    let lost = thread.and(down(pane));
    let lost = lost.map(|down| bar(pane, &key, &down, &SERVER));
    let tray = bound.is_none().then(|| crate::chat::tray::view(pane));
    let made = own.and_then(|thread| made::view(pane, &key, thread));
    let above = [lost, tray.flatten(), goal].into_iter().flatten();
    let above = above.chain(resting.into_iter().flatten());
    let above = above.chain([tree, made].into_iter().flatten()).collect();
    let asks = [card, question].into_iter().flatten().collect();
    let body = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .children(thread.map(|thread| hold(&key, id, thread)))
        .children(head)
        .child(conversation)
        .child(
            reading(col())
                .pb(6.0)
                .gap(8.0)
                // Invariant: what stands above the box shrinks and scrolls; the box never leaves.
                .shrink()
                .min_h(0.0)
                .children(orb)
                .children(crate::chat::composer::lists::above(
                    tokens, above, over, asks,
                ))
                .children(foot),
        );
    let fill = colour(tokens.pane_tint.alpha(tint));
    environment::beside(pane, cx, &key, body, fill)
}

/// The thread's composer: prompts, with what is attached.
fn composer<'a>(pane: &PaneCx<'a>, key: &'a str, thread: Option<&'a Thread>) -> Composer<'a> {
    let model = pane.model();
    Composer {
        key,
        pane: pane.pane,
        tokens: pane.tokens(),
        thread,
        starting: &[],
        draft: drawn(pane),
        refused: refused(pane),
        queued: thread
            .map(|t| model.wire.behind(&t.id).collect())
            .unwrap_or_default(),
        joining: thread.map_or((0, true), |t| model.wire.joining(&t.id)),
        recall: thread
            .map(|t| model.wire.recallable(&t.id))
            .into_iter()
            .flatten()
            .map(|(words, _)| words)
            .collect(),
        held: thread.is_some_and(|t| model.wire.holds(&t.id)),
        files: model.tables.get(yd_core::feed::FILES),
        hint: if model.attached.things.is_empty() {
            "Reply, @ a file, / a command"
        } else {
            "Ask about what you attached"
        },
        advising: thread.is_some_and(|t| model.wire.advising(&t.id)),
        stopping: thread.is_some_and(|t| crate::chat::composer::stopping(pane, t)),
        rewrite: pane.state(),
        improve: crate::chat::composer::rewrite::position(&model.wire, thread, false),
        search: crate::chat::composer::history::line(pane),
        unattached: pane
            .state::<crate::chat::composer::Unattached>()
            .and_then(|u| u.0.as_deref()),
        again: again::standing(pane.hub, pane.pane, thread),
        back: back::standing(pane.hub, pane.pane, thread),
        skills: thread.and_then(|thread| lists::known(&pane.hub.model.wire, &thread.cwd)),
        limits: limits::standing(pane, thread),
        watching: watching::standing(pane, thread),
        secret: secret::standing(pane, thread),
        form: Form::Pane,
        room: 0.0,
        send: Send::Prompt,
    }
}

/// The reading column: as wide as Just chat's and in the pane's middle once the pane is wider.
fn reading(column: El) -> El {
    column.w_full().max_w(WIDTH).self_center().px(MARGIN)
}

/// Gives the keyboard to the waiting card as the pane switches to a thread, unless the
/// composer has it. Incident: after a switch, Return pressed the sidebar row, not Run.
fn hold(key: &str, pane: PaneId, thread: &Thread) -> El {
    let (key, id) = (key.to_owned(), thread.id.clone());
    el().key(format!("{key}.shows.{}", thread.id.as_str()))
        .absolute(0.0, 0.0)
        .size(0.0, 0.0)
        .on_layout_tx(move |win: &mut Win, _: [f32; 4], tx: &mut Tx| {
            let mut first = false;
            // Only a switch hands it: on the pane's first thread the user has pressed nothing.
            chat_mut(win, pane, |chat| {
                first = chat.held.as_ref().is_some_and(|held| held != &id);
                chat.held = Some(id.clone());
            });
            let typing = win.edits.get(&yd_ui::win::field(pane, yd_ui::shown::DRAFT));
            if !first || typing.is_some_and(|edit| edit.focused) {
                return;
            }
            if let Some(ask) = crate::chat::approval::showing(win, pane) {
                tx.focus(format!("{key}.asks.row.{}", ask.as_str()), false);
            }
        })
}

/// The pane as the mockup's frame 23 has it: 280 wide, so its tray is the mockup's 264.
fn with_tray(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let pane = col().w(280.0).h_full();
    row()
        .w_full()
        .h_full()
        .child(spacer())
        .child(pane.child(alone(win, hub, cx, PaneKind::Chat)))
}

/// The pane as the mockup frames it: 336 wide at the window's right, under its tab bar.
fn framed(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let pane = col().w(336.0).h_full();
    row()
        .w_full()
        .h_full()
        .child(spacer())
        .child(pane.child(alone(win, hub, cx, PaneKind::Chat)))
}
