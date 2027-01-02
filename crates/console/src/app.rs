//! The protocol state machine and reducer: synchronous and deterministic,
//! so the drive harness runs this exact code over a fixture socket.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_client_protocol_schema::v2 as acp;
use ratatui::crossterm::event::{Event as CtEvent, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Direction;
use serde_json::{Value, json};
use yi_tui::colors::Theme;
use yi_tui::{Reply, UiEvent};
use yi_types::entry::Entry;

use crate::client::{ClientEvent, Outbound};
use crate::keys::{self, Action};
use crate::layout::{NavDirection, PaneId};
use crate::model::{
    ConsoleState, Link, Mode, PaneContent, RequestId, SessionId, SessionRow, SessionStatus, Zone,
    now_ms,
};
use crate::notify::{NoteQueue, OscFlavor};
use port::EventSeq;

pub(super) const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const LIST_POLL: Duration = Duration::from_secs(5);
const FLASH: Duration = Duration::from_secs(2);
const SPLIT_ANIM: Duration = Duration::from_millis(140);
const SPLIT_FROM: f32 = 0.88;
const QUIT_WINDOW: Duration = Duration::from_secs(1);

struct Anim {
    tab: usize,
    path: Vec<bool>,
    to: f32,
    start: Instant,
}

mod kind;
pub(crate) use editor::MAX_EDITOR_LINES;
pub use kind::{Ask, RequestKind};

pub(crate) struct Pending {
    pub(crate) kind: RequestKind,
    deadline: Option<Instant>,
    sent_us: u64,
}

pub struct App {
    pub state: ConsoleState,
    pub theme: Theme,
    pub kitty: bool,
    pub pointer: Option<(u16, u16)>,
    pub(crate) pending: HashMap<RequestId, Pending>,
    next_request: u64,
    born: Instant,
    next_list_poll: Instant,
    pub dirty: bool,
    /// Incident: a W1→W2→W1 flip inside one frame left ratatui's size unchanged, so it drew
    /// no clear over a screen the terminal had reflowed; every resize event now asks for one.
    pub pending_clear: bool,
    /// (rect, payload length, kitty id) of the placed notebook image; unchanged frames skip
    /// the retransmit, and a drawn clear empties it, since the clear took the image with it.
    pub notebook_image: std::collections::BTreeMap<PaneId, crate::placed::Placed>,
    animations: Vec<Anim>,
    pub animate: bool,
    pub cmd_hints: bool,
    pub autostart: bool,
    pub(crate) version: String,
    pub(crate) update_daemon: String,
    drafts: draft::Drafts,
    pub(crate) debugs: std::collections::BTreeMap<SessionId, yi_types::debug::DebugHeld>,
    pub(crate) tests: testing::Tests,
    /// When language help counts its milliseconds from.
    code_from: Instant,
    editor_drag: bool,
    pending_close: Option<PaneId>,
    notes: NoteQueue,
    news: notices::News,
    pub osc_flavor: OscFlavor,
    pub osc_out: Vec<String>,
    pub chime: prompt::Chime,
    pub hits: Option<crate::render::Hits>,
    /// The live drag over the frame, and the text the last draw read under it.
    pub selection: Option<crate::select::Drag>,
    pub selected: String,
    pub flash: Option<(String, Instant)>,
    pub(crate) last_input: Option<Instant>,
    /// What animations and the copy flash read; deadlines and polls stay on real time.
    pub clock: yi_tui::motion::Clock,
    pub avatars: crate::avatar::Avatars,
    pub accents: HashMap<String, usize>,
    /// Split path under an active border drag, pinned to its tab so a
    /// mid-drag tab switch can never resize a colliding path elsewhere.
    drag: Option<(usize, Vec<bool>)>,
    /// Invariant: a `replayedTo` offset is valid only while nothing later streamed for that
    /// session; any update clears it, keeping a skip-ahead resume equal to a full replay.
    resume_offsets: HashMap<SessionId, u64>,
    pending_prompts: HashMap<SessionId, String>,
    /// The last `_yi/event` seen per session; `None` between a resume and its first event.
    seq: HashMap<SessionId, Option<EventSeq>>,
    /// Sessions whose resume brought a `_yi/replay`: a resume without one is an old daemon.
    pub(crate) replayed: std::collections::HashSet<SessionId>,
    /// Chunks of a replay still streaming, per session and child; drawn at its last frame.
    replay_parts: HashMap<(SessionId, Option<String>), (u64, Vec<Entry>)>,
    /// The first ctrl+c anywhere; a second inside the window quits and leaves the daemon running.
    quit_at: Option<Instant>,
    /// When `_yi/shutdown` went out; the daemon hanging up or two seconds ends the console.
    shutdown_at: Option<Instant>,
    /// Auto-opened notebook panes by their last kernel activity; an idle one closes itself.
    pub(crate) auto_notebooks: HashMap<PaneId, Instant>,
    pub window_title: String,
    pub wake: Option<std::sync::mpsc::SyncSender<ClientEvent>>,
    pub(crate) launch_mode: Option<String>,
    /// Sessions already given this run's started mode; a mode the user sets later sticks.
    launch_mode_applied: std::collections::HashSet<SessionId>,
    handoffs: Vec<handoff::Handoff>,
    handoff_panes: HashMap<PaneId, String>,
    places: elsewhere::Places,
    held: detach::Held,
    /// The search under the palette's words; kept between openings, so its asks stay numbered.
    pub(crate) palette_search: Option<Box<crate::search_view::SearchPane>>,
}

fn frame(id: Option<u64>, method: &str, params: Value) -> Value {
    match id {
        Some(id) => json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        None => json!({"jsonrpc": "2.0", "method": method, "params": params}),
    }
}

impl App {
    pub fn new(root: String, theme: Theme) -> Self {
        Self {
            state: ConsoleState::new(root),
            theme,
            kitty: false,
            pointer: None,
            pending: HashMap::new(),
            next_request: 0,
            born: Instant::now(),
            next_list_poll: Instant::now() + LIST_POLL,
            dirty: true,
            pending_clear: false,
            notebook_image: Default::default(),
            animations: Vec::new(),
            cmd_hints: false,
            autostart: false,
            version: String::new(),
            update_daemon: "yi update".to_owned(),
            drafts: draft::Drafts::default(),
            tests: testing::Tests::default(),
            debugs: Default::default(),
            code_from: Instant::now(),
            editor_drag: false,
            pending_close: None,
            animate: false,
            notes: NoteQueue::default(),
            news: notices::News::default(),
            osc_flavor: OscFlavor::None,
            osc_out: Vec::new(),
            chime: prompt::Chime::default(),
            selection: None,
            selected: String::new(),
            flash: None,
            last_input: None,
            clock: yi_tui::motion::Clock::Real,
            hits: None,
            avatars: crate::avatar::Avatars::default(),
            accents: HashMap::new(),
            drag: None,
            resume_offsets: HashMap::new(),
            pending_prompts: HashMap::new(),
            seq: HashMap::new(),
            replayed: std::collections::HashSet::new(),
            replay_parts: HashMap::new(),
            quit_at: None,
            shutdown_at: None,
            auto_notebooks: HashMap::new(),
            window_title: String::new(),
            wake: None,
            launch_mode: None,
            launch_mode_applied: std::collections::HashSet::new(),
            handoffs: Vec::new(),
            handoff_panes: HashMap::new(),
            places: elsewhere::Places::default(),
            held: detach::Held::default(),
            palette_search: None,
        }
    }

    pub(crate) fn send_request(
        &mut self,
        outbound: &Outbound,
        kind: RequestKind,
        method: &str,
        params: Value,
    ) {
        if !self.connected() {
            return self.note(&format!("not connected — {method} not sent"));
        }
        self.next_request = self.next_request.wrapping_add(1);
        let id = self.next_request;
        if outbound.send(&frame(Some(id), method, params)) {
            let deadline = rewrite::deadline_of(&kind).map(|wait| Instant::now() + wait);
            self.pending.insert(
                RequestId(id),
                Pending {
                    kind,
                    deadline,
                    sent_us: yi_types::trace::now_us(),
                },
            );
        } else {
            self.note("send failed: daemon link is down or wedged");
        }
        self.dirty = true;
    }

    pub(crate) fn apply_launch_mode(&mut self, outbound: &Outbound, session: &SessionId) {
        let Some(mode) = self.launch_mode.clone() else {
            return;
        };
        if !self.launch_mode_applied.insert(session.clone()) {
            return;
        }
        self.send_request(
            outbound,
            RequestKind::SetConfig(session.clone()),
            "session/set_config_option",
            json!({
                "sessionId": session.0,
                "configId": "mode",
                "type": "id",
                "value": mode,
            }),
        );
    }

    pub(crate) fn note(&mut self, text: &str) {
        match self.focused_chat() {
            Some(chat) => chat.app.notice(text),
            None => self.state.banner = Some(text.to_owned()),
        }
        self.dirty = true;
    }

    fn connected(&self) -> bool {
        self.state.link == Link::Connected
    }

    pub fn tick(&mut self, outbound: &Outbound) {
        let now = Instant::now();
        let expired: Vec<RequestId> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.deadline.is_some_and(|at| at <= now))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(pending) = self.pending.remove(&id) {
                self.expired(outbound, &pending.kind);
            }
        }
        if self.connected() && now >= self.next_list_poll {
            self.next_list_poll = now + LIST_POLL;
            self.send_request(outbound, RequestKind::ListDaemon, "session/list", json!({}));
        }
        let shown = self.clock.now();
        self.tick_animations(shown);
        self.scroll_drag();
        if self
            .flash
            .as_ref()
            .is_some_and(|(_, at)| shown.saturating_duration_since(*at) > FLASH)
        {
            self.flash = None;
            self.dirty = true;
        }
        self.close_idle_notebooks(now);
        self.tick_notes(shown);
        self.tick_places(outbound);
        self.tick_records(outbound, now);
        self.pump_drafts(outbound, now);
        self.pump_code(outbound, now);
        self.pump_searches(outbound, now);
        self.pump_tests(outbound, now);
        self.pump_debug(outbound, now.saturating_duration_since(self.born));
        self.poll_terminals();
        self.pump_watches(outbound);
        self.pump_handoffs(outbound);
        self.pump_chats(outbound);
        self.pump_panes();
        self.let_go(outbound, now);
        if self
            .shutdown_at
            .is_some_and(|at| now.saturating_duration_since(at) > Duration::from_secs(2))
        {
            self.state.quit = true;
        }
    }

    fn stop_daemon_and_quit(&mut self, outbound: &Outbound) {
        outbound.stop_restarting();
        if !self.connected() {
            self.state.quit = true;
            return;
        }
        self.send_request(outbound, RequestKind::Shutdown, "_yi/shutdown", json!({}));
        self.shutdown_at = Some(Instant::now());
    }

    fn tick_animations(&mut self, now: Instant) {
        self.dirty |= self.state.tick_names(now);
        let mut index = 0;
        while index < self.animations.len() {
            let Some(anim) = self.animations.get(index) else {
                break;
            };
            let t =
                now.saturating_duration_since(anim.start).as_secs_f32() / SPLIT_ANIM.as_secs_f32();
            let inverse = 1.0 - t.clamp(0.0, 1.0);
            let ratio = SPLIT_FROM + (anim.to - SPLIT_FROM) * (1.0 - inverse * inverse * inverse);
            let (tab, path) = (anim.tab, anim.path.clone());
            if let Some(tab) = self.state.tabs.get_mut(tab) {
                tab.layout.set_ratio_at(&path, ratio);
            }
            self.dirty = true;
            if t >= 1.0 {
                self.animations.remove(index);
            } else {
                index = index.saturating_add(1);
            }
        }
    }

    pub fn reduce_client(&mut self, outbound: &Outbound, event: ClientEvent) {
        match event {
            ClientEvent::Connected => {
                self.state.link = Link::Connected;
                self.forget_held();
                self.state.route = None;
                // Whoever answers now may be a newer Yi than the one that could not commit.
                let diffs = self.state.diffs.values_mut();
                diffs.for_each(|diff| diff.commit.older = false);
                self.state.banner = None;
                self.park_prompts();
                self.send_request(
                    outbound,
                    RequestKind::Initialize,
                    "initialize",
                    self.hello(),
                );
            }
            ClientEvent::Disconnected { .. } if self.shutdown_at.is_some() => {
                self.state.quit = true;
            }
            ClientEvent::Disconnected { reason } => {
                self.state.link = Link::Disconnected { reason };
                // Cancel correctness: nothing in flight survives the socket but a prompt.
                self.park_prompts();
                self.dirty = true;
            }
            ClientEvent::BadFrame => {
                self.state.dropped_frames = self.state.dropped_frames.saturating_add(1);
                self.dirty = true;
            }
            ClientEvent::Frame(value) => self.reduce_frame(outbound, value),
            ClientEvent::Input(event) => {
                let _span = yi_types::trace::span("console.input");
                self.handle_event(outbound, event);
            }
            ClientEvent::InputClosed(_) => self.state.quit = true,
            ClientEvent::Route(route) => {
                self.state.route = Some(route);
                self.dirty = true;
            }
            ClientEvent::Wake => {}
        }
    }

    fn reduce_frame(&mut self, outbound: &Outbound, mut value: Value) {
        let _span = yi_types::trace::enabled().then(|| {
            let kind = value
                .pointer("/params/update/sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("frame");
            yi_types::trace::span(format!("console.reduce {kind}"))
        });
        let method = value.get("method").and_then(Value::as_str);
        match method {
            None => self.reduce_response(outbound, &value),
            Some("session/update") => {
                if let Some(params) = value.get_mut("params").map(Value::take)
                    && let Some(update) = port::update_params(params)
                {
                    // An agent event shows only through a pane's chat, which asks for its frame.
                    let event = matches!(&update.update,
                        acp::SessionUpdate::Other(e) if e.session_update == "_yi/event");
                    self.reduce_update(outbound, update);
                    self.dirty |= !event;
                } else {
                    self.state.dropped_frames = self.state.dropped_frames.saturating_add(1);
                    self.dirty = true;
                }
            }
            Some("session/request_permission") => {
                let id = value.get("id").and_then(Value::as_str).map(str::to_owned);
                let params = value.get("params").cloned().and_then(|params| {
                    serde_json::from_value::<acp::RequestPermissionRequest>(params).ok()
                });
                match (id, params) {
                    (Some(request_id), Some(params)) => {
                        let session = SessionId(params.session_id.0.to_string());
                        self.state
                            .set_session_status(&session, SessionStatus::Blocked);
                        self.notes
                            .arm(&session, SessionStatus::Blocked, self.clock.now());
                        self.offer_ask(request_id, params);
                    }
                    _ => {
                        self.state.dropped_frames = self.state.dropped_frames.saturating_add(1);
                    }
                }
                self.dirty = true;
            }
            Some(method) => self.asked(outbound, method, &value),
        }
    }

    fn reduce_response(&mut self, outbound: &Outbound, value: &Value) {
        let Some(id) = value.get("id").and_then(Value::as_u64) else {
            return;
        };
        let Some(pending) = self.pending.remove(&RequestId(id)) else {
            return;
        };
        rewrite::trace_answered(&pending);
        if self.absorb_side(&pending.kind, value) {
            return;
        }
        let _span = yi_types::trace::span("console.reduce_response");
        if self.pane_reply(outbound, &pending.kind, value) {
            return;
        }
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            self.note(&format!("{:?}: {message}", pending.kind));
            return;
        }
        let result = value.get("result").cloned().unwrap_or(Value::Null);
        match pending.kind {
            RequestKind::Initialize => self.initialized(outbound, &result),
            RequestKind::ListWorker => {
                self.merge_worker_list(&result);
                if self.state.order.is_empty() {
                    self.note("no sessions for this root — alt+n starts one");
                }
            }
            RequestKind::ListDaemon => self.merge_daemon_list(&result),
            RequestKind::Tracked(session, paths, open) => {
                self.absorb_tracked(&session, &paths, &result, open)
            }
            RequestKind::BranchDiff(session) => self.absorb_branch(&session, &result),
            RequestKind::Why(session) => self.absorb_why(&session, &result),
            RequestKind::SetConfig(_)
            | RequestKind::Settings(..)
            | RequestKind::Manage(_)
            | RequestKind::Fork(_)
            | RequestKind::Steer(..)
            | RequestKind::Shutdown
            | RequestKind::Sidebar(_)
            | RequestKind::Rewrite(..)
            | RequestKind::Suggest(..)
            | RequestKind::Recap(..)
            | RequestKind::Watch(_)
            | RequestKind::Folders(_)
            | RequestKind::Log(_)
            | RequestKind::Handoff
            | RequestKind::Draft(_)
            | RequestKind::Tests(..)
            | RequestKind::Debug(..)
            | RequestKind::History(_)
            | RequestKind::WhoWrote(..)
            | RequestKind::Code(..)
            | RequestKind::CodeChange(_)
            | RequestKind::Detach(_)
            | RequestKind::Search(..)
            | RequestKind::Edits(_)
            | RequestKind::SearchFile(..)
            | RequestKind::Commit(..) => {}
            RequestKind::Open(name) => self.note(&format!("launched {name}")),
            RequestKind::Slash(session) => {
                if let Some(text) = result.get("text").and_then(Value::as_str) {
                    self.fan_out(&session, || UiEvent::Reply(Reply::Notice(text.to_owned())));
                }
                // A `/pin` the daemon answered moves the row now, not at the next poll.
                self.send_request(outbound, RequestKind::ListDaemon, "session/list", json!({}));
            }
            RequestKind::Secret(session) => {
                let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let text = result
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.fan_out(&session, || {
                    UiEvent::Reply(Reply::SecretOutcome {
                        ok,
                        text: text.clone(),
                    })
                });
            }
            RequestKind::Rewind(session) => self.absorb_rewind(&session, &result),
            RequestKind::Plan(session) => {
                let plan = result.get("plan").cloned().unwrap_or(Value::Null);
                let subplans = result.get("subplans").cloned().unwrap_or(Value::Null);
                let decoded =
                    serde_json::from_value::<yi_types::plan::doc::Plan>(plan).map(|plan| {
                        let subplans: Vec<yi_types::plan::doc::Plan> =
                            serde_json::from_value(subplans).unwrap_or_default();
                        (plan, subplans)
                    });
                self.fan_out(&session, || {
                    UiEvent::Reply(match &decoded {
                        Ok((plan, subplans)) => Reply::Plan {
                            plan: plan.clone(),
                            subplans: subplans.clone(),
                        },
                        Err(error) => Reply::Notice(format!("/plantree: {error}")),
                    })
                });
            }
            RequestKind::NewSession(pane_id, root) => {
                if let Some(session_id) = result.get("sessionId").and_then(Value::as_str) {
                    let session = SessionId(session_id.to_owned());
                    self.state.upsert_row(SessionRow {
                        id: session.clone(),
                        root,
                        status: SessionStatus::Idle,
                        attached: true,
                        name: None,
                        created_ms: now_ms(),
                        last_ms: 0,
                        pinned: None,
                    });
                    self.hold(&session);
                    self.bind_pane(pane_id, &session);
                    self.absorb_result(&session, &result);
                    self.apply_launch_mode(outbound, &session);
                    self.mark_seen(outbound, &session);
                }
            }
            RequestKind::Resume(session) => self.finish_resume(outbound, session, &result),
            RequestKind::Prompt(_) => {
                self.send_request(outbound, RequestKind::ListDaemon, "session/list", json!({}));
            }
            RequestKind::Pin(session) => self.absorb_pin(&session, &result),
            RequestKind::Cancel | RequestKind::Seen | RequestKind::SetRewriteLength(_) => {}
        }
        self.dirty = true;
    }

    fn reduce_update(&mut self, outbound: &Outbound, update: acp::UpdateSessionNotification) {
        let id = SessionId(update.session_id.0.to_string());
        if port::writes_transcript(&update.update) {
            self.resume_offsets.remove(&id);
            self.state.parked.remove(&id);
        }
        self.absorb_review(&id, &update.update);
        let update = match update.update {
            acp::SessionUpdate::Other(extension) => {
                return self.reduce_extension(outbound, &id, extension);
            }
            other => other,
        };
        if let acp::SessionUpdate::StateUpdate(state) = &update {
            let focused = self.state.focused_session().as_ref() == Some(&id);
            let mut status = SessionStatus::from_state(state, false);
            let was_working = self
                .state
                .sessions
                .get(&id)
                .is_some_and(|row| row.status == SessionStatus::Working);
            if status == SessionStatus::Working && !was_working {
                self.state.children.remove(&id);
                self.state.children_evicted.remove(&id);
            }
            // A pane the user is looking at needs no unseen shout.
            if focused && status == SessionStatus::DoneUnseen {
                status = SessionStatus::Idle;
            }
            self.state.set_session_status(&id, status);
            if let Some(row) = self.state.sessions.get_mut(&id) {
                row.last_ms = row.last_ms.max(now_ms());
            }
            match status {
                SessionStatus::Blocked => {
                    self.notes.arm(&id, status, self.clock.now());
                }
                _ => self.notes.disarm(&id),
            }
        }
        if let acp::SessionUpdate::UsageUpdate(usage) = &update {
            for chat in self.state.chats_mut(&id) {
                chat.app.set_context_window(usage.size);
            }
        }
        self.absorb_edit(outbound, &id, &update);
        self.absorb_kernel(&id, &update);
        self.absorb_job(&id, &update);
        self.fill_notebook(&id, &update);
    }

    fn mark_seen(&mut self, outbound: &Outbound, session: &SessionId) {
        self.notes.disarm(session);
        let unseen = self.state.sessions.get_mut(session).is_some_and(|row| {
            let unseen = row.status == SessionStatus::DoneUnseen;
            if unseen {
                row.status = SessionStatus::Idle;
            }
            unseen
        });
        self.send_request(
            outbound,
            RequestKind::Seen,
            "_yi/seen",
            json!({"sessionId": session.0}),
        );
        if unseen {
            self.ask_recap(outbound, session, None, true);
        }
    }

    pub(crate) fn open_selected(&mut self, outbound: &Outbound) {
        if !self.connected() {
            self.note("not connected");
            return;
        }
        let Some(session) = self.state.selected_id().cloned() else {
            return;
        };
        let Some(pane_id) = self.state.focused_pane_id() else {
            return;
        };
        yi_types::trace::opened();
        self.resume_into(outbound, pane_id, &session);
        self.state.focus_panes();
    }
    /// Opening is not resuming: a resume is a sidebar pick, never the boot default.
    fn autostart_session(&mut self, outbound: &Outbound) {
        let bound = self
            .state
            .panes
            .values()
            .any(|pane| pane.session().is_some());
        if !bound {
            self.new_session(outbound, (0, 0));
        }
    }

    pub(super) fn apply_action(&mut self, outbound: &Outbound, action: Action) {
        match action {
            Action::SplitRight => self.open_chat_beside(outbound, Some(Direction::Horizontal)),
            Action::SplitDown => self.open_chat_beside(outbound, Some(Direction::Vertical)),
            Action::ClosePane => match self.close_tab_or_pane() {
                None => self.note("last pane — alt+q quits"),
                Some(mut pane) => {
                    if let Some(ask) = pane.take_ask() {
                        self.cancel_ask(outbound, ask.request_id);
                    }
                }
            },
            Action::Zoom => {
                if let Some(tab) = self.state.tab_mut() {
                    tab.zoomed = !tab.zoomed;
                }
            }
            Action::FocusLeft => self.focus_direction(NavDirection::Left),
            Action::FocusRight => self.focus_direction(NavDirection::Right),
            Action::FocusUp => self.focus_direction(NavDirection::Up),
            Action::FocusDown => self.focus_direction(NavDirection::Down),
            Action::NewTab => self.open_chat_beside(outbound, None),
            Action::NextTab => {
                let next = self
                    .state
                    .active_tab
                    .saturating_add(1)
                    .checked_rem(self.state.tabs.len())
                    .unwrap_or(0);
                self.state.select_tab(next);
            }
            Action::PrevTab => {
                let len = self.state.tabs.len().max(1);
                let prev = self
                    .state
                    .active_tab
                    .checked_add(len.saturating_sub(1))
                    .and_then(|sum| sum.checked_rem(len))
                    .unwrap_or(0);
                self.state.select_tab(prev);
            }
            Action::SelectTab(n) => self.state.select_tab(usize::from(n).saturating_sub(1)),
            Action::Snap(_) | Action::Shift(_) => self.layout_action(outbound, action),
            Action::NewSession => self.new_session(outbound, (0, 0)),
            Action::Navigator => {
                self.state.mode = Mode::Navigator {
                    query: String::new(),
                    selected: 0,
                };
            }
            Action::ToggleZone => self.state.cycle_zone(),
            Action::ScrollUp => self.scroll_focused(3),
            Action::ScrollDown => self.scroll_focused(-3),
            Action::PageUp => self.scroll_focused(20),
            Action::PageDown => self.scroll_focused(-20),
            Action::SelectSlot(n) => self.select_slot(outbound, n),
            Action::Quit | Action::StopDaemon => self.leave(outbound, action),
            Action::Keys => self.open_settings(outbound, crate::settings::KEYS),
            Action::Settings => self.open_settings(outbound, 0),
            Action::ToggleSidebar => {
                self.state.cycle_sidebar();
                let value = json!({"id": "console.sidebar", "value": self.state.sidebar.key()});
                self.save_side(outbound, value);
            }
            Action::Menu => self.open_menu_for_focus(),
            Action::Pin => self.pin_focus(outbound),
            Action::ToggleNotebook => self.toggle_side(outbound, diffs::SideKind::Notebook),
            Action::ToggleDiff => self.toggle_side(outbound, diffs::SideKind::Diff),
            Action::OpenTerminal => self.open_terminal(),
            Action::OpenEditor => self.toggle_files(),
            Action::OpenBrowser => self.open_browser(),
            Action::Search => self.open_search(),
            Action::Tests => self.open_tests(),
            Action::OpenDebugger => self.toggle_debugger(outbound),
            Action::Find => self.open_navigator("/"),
            Action::Timeline => self.toggle_timeline(),
            Action::WhoWrote => self.ask_who_wrote(outbound),
            Action::Code(ask) => self.code_ask(ask, Instant::now()),
            Action::NewElsewhere => self.open_navigator(elsewhere::IN),
            Action::Records => self.toggle_records(outbound),
            Action::AttachChat => self.open_navigator(attach::ATTACH),
            Action::Comment => self.comment_on_review(outbound),
            Action::Save | Action::Undo | Action::Redo => {
                if !self.editor_action(action) {
                    self.note("no editor pane is focused");
                }
            }
        }
        if let Some(session) = self.state.focused_session()
            && self
                .state
                .sessions
                .get(&session)
                .is_some_and(|row| row.status == SessionStatus::DoneUnseen)
        {
            self.mark_seen(outbound, &session);
        }
        self.dirty = true;
    }

    fn select_slot(&mut self, outbound: &Outbound, n: u8) {
        let session = self
            .state
            .visible_rows()
            .get(usize::from(n).saturating_sub(1))
            .and_then(|index| self.state.order.get(*index))
            .cloned();
        let Some(session) = session else {
            return self.note(&format!("no session in slot {n}"));
        };
        if let Some(pane_id) = self.state.focused_pane_id() {
            self.resume_into(outbound, pane_id, &session);
            self.state.focus_panes();
        }
    }

    fn split_share(&mut self, direction: Direction, to: f32) {
        let start = if self.animate { SPLIT_FROM } else { to };
        let Some(path) = self.state.split_focused_at(direction, start) else {
            return;
        };
        if self.animate {
            self.animations.push(Anim {
                tab: self.state.active_tab,
                path,
                to,
                start: self.clock.now(),
            });
        }
    }

    fn focus_direction(&mut self, direction: NavDirection) {
        let area = ratatui::layout::Rect::new(0, 0, 200, 100);
        if let Some(tab) = self.state.tab_mut() {
            tab.layout.focus_direction(direction, area);
        }
    }

    pub fn handle_event(&mut self, outbound: &Outbound, event: CtEvent) {
        self.touched(&event);
        let front = self.front_file();
        match event {
            CtEvent::FocusGained => self.news.away = false,
            CtEvent::FocusLost => self.news.away = true,
            CtEvent::Key(key) if yi_tui::keymap::is_pasted_control(&key) => {}
            CtEvent::Key(key) => {
                yi_types::trace::key();
                if self.skip_title() {
                    return;
                }
                if self.selection.take().is_some() {
                    self.dirty = true;
                }
                self.handle_key(outbound, key);
            }
            CtEvent::Resize(cols, rows) => self.resized(cols, rows),
            CtEvent::Mouse(mouse) => self.mouse_event(outbound, mouse),
            CtEvent::Paste(text) => self.paste(text),
        }
        if let Some(left) = front.filter(|_| self.front_file() != front) {
            self.code_left(left);
        }
    }

    fn handle_key(&mut self, outbound: &Outbound, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::SUPER) {
            self.cmd_hints = true;
        }
        match self.state.mode {
            Mode::Navigator { .. } => return self.handle_navigator_key(outbound, key),
            Mode::Menu(_) => return self.menu_key(outbound, key),
            Mode::Code(_) => return self.code_box_key(outbound, &key),
            Mode::Normal if self.keys_held() => return self.held_key(outbound, key),
            Mode::Normal | Mode::Prefix => {}
        }
        if matches!(self.state.mode, Mode::Prefix) {
            self.state.mode = Mode::Normal;
            if let Some(action) = keys::prefixed(&key) {
                self.apply_action(outbound, action);
            }
            self.dirty = true;
            return;
        }
        if keys::is_prefix(&key) {
            self.state.mode = Mode::Prefix;
            self.dirty = true;
            return;
        }
        if self.state.zone == Zone::Panes && (self.browser_key(&key) || self.terminal_key(&key)) {
            return;
        }
        if self.state.zone == Zone::Panes && self.debug_key(outbound, &key) {
            return;
        }
        let on_chat = self.state.zone == Zone::Panes && self.on_chat();
        let multi = self
            .state
            .tab()
            .is_some_and(|tab| tab.layout.pane_ids().len() > 1);
        if let Some(action) = keys::direct(&key) {
            if !self.chord_to_pane(action, &key, on_chat, multi) {
                return self.apply_action(outbound, action);
            }
            if self.on_editor() {
                return self.editor_key(key);
            }
            if self.on_search() {
                return self.found_key(outbound, key);
            }
            if self.on_tests() {
                return self.tests_key(key);
            }
            return self.chat_event(CtEvent::Key(key));
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if on_chat && self.chat_takes_ctrl_c() {
                return self.chat_event(CtEvent::Key(key));
            }
            let now = Instant::now();
            if self
                .quit_at
                .is_some_and(|at| now.saturating_duration_since(at) < QUIT_WINDOW)
            {
                return self.leave(outbound, Action::Quit);
            }
            self.quit_at = Some(now);
            self.note("ctrl+c again quits and leaves the daemon running");
            if on_chat {
                self.chat_event(CtEvent::Key(key));
            }
            return;
        }
        match self.state.zone {
            Zone::Sidebar => match key.code {
                KeyCode::Up | KeyCode::Down => {
                    self.state.move_cursor(key.code == KeyCode::Down);
                    self.dirty = true;
                }
                KeyCode::Enter => match self.state.header.clone() {
                    Some(root) => {
                        self.state.fold_from_header(&root);
                        self.dirty = true;
                    }
                    None => self.open_selected(outbound),
                },
                _ => {}
            },
            Zone::Panes if self.on_editor() => self.editor_key(key),
            Zone::Panes if self.on_notebook() => {
                if let (KeyCode::Char('v'), Some(pane)) = (key.code, self.state.focused_pane_mut())
                    && let PaneContent::Notebook { full, drawn, .. } = &mut pane.content
                {
                    *full = !*full;
                    *drawn = None;
                    pane.scroll_from_bottom = 0;
                    self.dirty = true;
                }
            }
            Zone::Panes if self.on_review().is_some() => self.review_key(key),
            Zone::Panes if self.on_search() => self.found_key(outbound, key),
            Zone::Panes if self.on_tests() => self.tests_key(key),
            Zone::Panes if self.on_records() => self.records_key(key),
            Zone::Panes if self.on_page() => self.page_key(outbound, key),
            Zone::Panes => {
                let child = if key.code == KeyCode::Enter {
                    self.take_pick_child()
                } else {
                    None
                };
                match child {
                    Some(child) => {
                        if let Some(pane) = self.state.focused_pane_id() {
                            self.open(outbound, pane, &child);
                        }
                    }
                    None => self.chat_event(CtEvent::Key(key)),
                }
            }
        }
    }
}

mod asks;
mod attach;
pub(crate) mod browser;
mod chat;
mod child_pane;
mod code;
pub(crate) mod comment;
mod commit;
mod debug;
mod detach;
mod diffs;
pub(crate) mod draft;
mod editor;
mod elsewhere;
mod files;
mod handoff;
mod hello;
pub(crate) mod ids;
mod menu;
mod mouse;
mod navigator;
mod notebook;
mod notices;
mod past;
pub mod port;
mod prompt;
mod recap;
mod records;
mod remote;
pub(crate) mod review;
mod rewrite;
mod rows;
mod search;
mod session_open;
mod settings;
mod show;
pub(crate) mod snap;
mod suggest;
mod terminal;
mod testing;
mod watch;

pub use debug::FileMarks;
pub use mouse::MouseKind;
pub use navigator::PaletteEntry;
pub(crate) use remote::settings_title;
