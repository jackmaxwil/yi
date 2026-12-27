//! Solo's chat bound to a pane: the `App` is built at bind time, fed the wire's events,
//! and drained of what it asks its session — one place per direction.

use std::collections::BTreeSet;
use std::sync::mpsc::TryRecvError;

use agent_client_protocol_schema::v2 as acp;
use ratatui::crossterm::event::{Event as CtEvent, KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use yi_tui::app::command_channel;
use yi_tui::input::handle_terminal_event;
use yi_tui::{Command, Reply, TuiOptions, UiEvent};
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, RunEnd};
use yi_types::message::AgentMessage;
use yi_types::subagent::{ChildId, ChildStatus, ChildUpdate};

use super::port::{Config, Decoded, PortRequest, RemotePort, Replay, config_of, decode};
use super::{App, RequestKind};
use crate::client::Outbound;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{Chat, PaneContent, SessionId};

const CHILD_ROW_CAP: usize = 32;

/// Invariant: the reducer only asks; the terminal loop plays, so a test makes no sound.
#[derive(Default)]
pub struct Chime {
    pub due: bool,
    /// Prompts and steers typed here and not yet answered, the only runs that chime.
    waiting: Vec<(SessionId, String, bool)>,
}

/// A child first heard of at its end (retired before this console saw it run) gets no row;
/// a full cache gives up its oldest finished row, never the new one.
fn rewound_reply(entries: Vec<Entry>) -> Reply {
    Reply::Rewound {
        entries,
        unsent: None,
        abandoned: None,
    }
}

fn keep_child_row(
    rows: &mut Vec<ChildUpdate>,
    evicted: &mut BTreeSet<ChildId>,
    child: &ChildUpdate,
) {
    if let Some(slot) = rows.iter_mut().find(|row| row.id == child.id) {
        *slot = child.clone();
        return;
    }
    let running =
        |row: &ChildUpdate| matches!(row.status, ChildStatus::Running | ChildStatus::Other(_));
    if !running(child) {
        return;
    }
    if rows.len() >= CHILD_ROW_CAP {
        let oldest_finished = rows.iter().position(|row| !running(row)).unwrap_or(0);
        evicted.insert(rows.remove(oldest_finished).id);
    }
    evicted.remove(&child.id);
    rows.push(child.clone());
}

impl App {
    pub(super) fn chat_for(&mut self, session: &SessionId) -> Box<Chat> {
        match self.state.parked.remove(session) {
            Some(mut chat) => {
                chat.orb = yi_tui::orb::Tick::default();
                chat.logos = yi_tui::logos::Tick::default();
                chat.card = yi_tui::question::CardTick::default();
                chat.slot = None;
                chat
            }
            None => self.make_chat(session),
        }
    }

    pub(super) fn make_chat(&self, session: &SessionId) -> Box<Chat> {
        let chat = self.build_chat(session);
        if let Some(start) = self.state.rewriters.get(session) {
            let _ = chat.events.0.send(UiEvent::Reply(Reply::Rewriter(*start)));
        }
        if self.state.suggesters.contains(session) {
            let _ = chat.events.0.send(UiEvent::Reply(Reply::Suggester));
        }
        chat
    }

    fn build_chat(&self, session: &SessionId) -> Box<Chat> {
        let row = self.state.sessions.get(session);
        let options = TuiOptions {
            model: yi_tui::model::model_or_stub("", ""),
            session_name: session.0.clone(),
            cwd: row.map_or_else(|| self.state.root.clone(), |row| row.root.clone()),
            lane: None,
            context_window: 0,
            session_dir: String::new(),
            keys: Vec::new(),
            initial_prompt: None,
            pace: self.state.chat_pace,
            follow: self.state.chat_follow,
            subagent_linger: self.state.chat_subagent_linger,
            assist: self.state.chat_assist.clone(),
            start_notice: None,
        };
        let theme = yi_tui::colors::Theme {
            run: true,
            ..self.theme
        };
        let mut app = yi_tui::app::App::new(options, theme, yi_tui::keymap::default_keymap(), 80);
        app.set_clock(self.clock);
        app.set_pane();
        Box::new(Chat {
            app,
            pages: Default::default(),
            port: RemotePort::default(),
            orb: yi_tui::orb::Tick::default(),
            phase: 0,
            logos: yi_tui::logos::Tick::default(),
            card: yi_tui::question::CardTick::default(),
            slot: None,
            ask: None,
            events: std::sync::mpsc::channel(),
            commands: command_channel(),
        })
    }

    pub(super) fn focused_chat(&mut self) -> Option<&mut Chat> {
        match &mut self.state.focused_pane_mut()?.content {
            PaneContent::Session {
                chat: Some(chat), ..
            } => Some(chat.as_mut()),
            _ => None,
        }
    }

    pub(super) fn on_chat(&self) -> bool {
        self.state
            .focused_pane()
            .is_some_and(|pane| matches!(pane.content, PaneContent::Session { chat: Some(_), .. }))
    }

    /// The chord goes to the pane exactly when the screen says so: a popup or a gray suggestion
    /// owns Tab, a lone chat owns the arrows, and a draft owns alt+b, Ghostty's Option+Left.
    pub(super) fn chord_to_pane(
        &mut self,
        action: Action,
        key: &KeyEvent,
        on_chat: bool,
        multi: bool,
    ) -> bool {
        match action {
            Action::ToggleZone => self.on_search() || (on_chat && self.tab_stays_in_chat()),
            Action::FocusLeft | Action::FocusRight | Action::FocusUp | Action::FocusDown => {
                on_chat && !multi
            }
            Action::PageUp | Action::PageDown => {
                self.on_editor() || self.on_search() || self.on_tests()
            }
            Action::Undo | Action::Redo => on_chat,
            Action::ToggleSidebar => {
                on_chat && key.modifiers.contains(KeyModifiers::ALT) && self.chat_takes_ctrl_c()
            }
            _ => false,
        }
    }

    pub(super) fn scroll_focused(&mut self, delta: isize) {
        if let Some(pane) = self.state.focused_pane_mut() {
            pane.scroll_by(delta);
            self.dirty = true;
        }
    }

    pub(super) fn chat_takes_ctrl_c(&mut self) -> bool {
        self.focused_chat()
            .is_some_and(|chat| chat.app.takes_ctrl_c())
    }

    pub(super) fn tab_stays_in_chat(&self) -> bool {
        self.state
            .focused_pane()
            .is_some_and(|pane| match &pane.content {
                PaneContent::Session {
                    chat: Some(chat), ..
                } => chat.app.bottom_open() || chat.app.ghost_showing(),
                _ => false,
            })
    }

    pub fn chat_running(&self) -> bool {
        self.state
            .focused_pane()
            .is_some_and(|pane| match &pane.content {
                PaneContent::Session {
                    chat: Some(chat), ..
                } => chat.app.is_running(),
                _ => false,
            })
    }

    pub(super) fn fan_out(&mut self, session: &SessionId, make: impl Fn() -> UiEvent) {
        if let Some(chat) = self.state.parked.get_mut(session) {
            let _ = chat.events.0.send(make());
        }
        for pane in self.state.panes.values_mut() {
            if let PaneContent::Session {
                session: Some(bound),
                chat: Some(chat),
            } = &mut pane.content
                && bound == session
            {
                // Incident: resetting the scroll here pinned every reader to the bottom mid-turn.
                let _ = chat.events.0.send(make());
                self.dirty = true;
            }
        }
    }

    pub(super) fn drop_frame(&mut self) {
        self.state.dropped_frames = self.state.dropped_frames.saturating_add(1);
        self.dirty = true;
    }

    pub(super) fn reduce_extension(
        &mut self,
        outbound: &Outbound,
        id: &SessionId,
        extension: acp::OtherSessionUpdate,
    ) {
        let Ok(decoded) = decode(extension) else {
            return self.drop_frame();
        };
        match decoded {
            Decoded::Event { seq, child, event } => {
                let last = self.seq.get(id).copied().flatten();
                if !seq.follows(last) {
                    return self.heal(outbound, id);
                }
                self.seq.insert(id.clone(), Some(seq));
                if child.is_none()
                    && matches!(*event, AgentEvent::AgentStart | AgentEvent::AgentEnd { .. })
                {
                    self.state.edged.insert(id.clone());
                }
                match &*event {
                    AgentEvent::AgentStart if child.is_none() => self.news.started(id),
                    AgentEvent::AgentEnd { messages, reason } if child.is_none() => {
                        let aborted = *reason == Some(RunEnd::Aborted);
                        let answered = self.chime_for(id, messages, aborted);
                        let run = (messages.as_slice(), reason.as_ref());
                        self.news.ended(id, run, answered, self.clock.now());
                    }
                    _ => {}
                }
                self.fan_out(id, || match &child {
                    Some(child_id) => UiEvent::Child {
                        child_id: child_id.clone(),
                        event: (*event).clone(),
                    },
                    None => UiEvent::Agent((*event).clone()),
                });
                if let Some(child_id) = &child {
                    self.fan_out_child(id, child_id, || UiEvent::Child {
                        child_id: child_id.clone(),
                        event: (*event).clone(),
                    });
                }
            }
            Decoded::Gap => self.heal(outbound, id),
            Decoded::Replay(replay, entries) => self.absorb_replay(outbound, id, &replay, entries),
            Decoded::Goal(goal) => {
                for chat in self.state.chats_mut(id) {
                    chat.port.set_goal(goal.clone());
                }
                self.dirty = true;
            }
            Decoded::Workdir { cwd, lane } => {
                for chat in self.state.chats_mut(id) {
                    chat.app.set_workdir(cwd.clone(), lane.clone());
                }
                self.dirty = true;
            }
            Decoded::Todo(todos) => {
                for chat in self.state.chats_mut(id) {
                    chat.port.set_todos(todos.clone());
                }
                self.dirty = true;
            }
            Decoded::Name(name) => {
                if let Some(row) = self.state.sessions.get_mut(id) {
                    row.name = Some(name.clone());
                }
                self.dirty = true;
            }
            Decoded::Claims(claims) => {
                for chat in self.state.chats_mut(id) {
                    chat.port.set_claims(claims.clone());
                }
                self.dirty = true;
            }
            Decoded::Plan(plan) => {
                for chat in self.state.chats_mut(id) {
                    chat.port.set_plan(plan.clone());
                }
                self.dirty = true;
            }
            Decoded::Config(config) => {
                // A pick's two requests each echo a frame before their answers; only the last announces.
                let own = RequestKind::SetConfig(id.clone());
                let in_flight = self.pending.values().filter(|p| p.kind == own).count();
                self.apply_config(id, &config, in_flight <= 1);
                if let Some(start) = config.rewriter {
                    self.learn_rewriter(id, start);
                }
                if config.suggester {
                    self.learn_suggester(id);
                }
            }
            Decoded::Child(child) => {
                let rows = self.state.children.get(id).map_or(&[][..], Vec::as_slice);
                let before = rows.iter().find(|row| row.id == child.id);
                self.news.child(id, (before, &child), self.clock.now());
                let evicted = self.state.children_evicted.entry(id.clone()).or_default();
                keep_child_row(
                    self.state.children.entry(id.clone()).or_default(),
                    evicted,
                    &child,
                );
                self.fan_out(id, || UiEvent::ChildUpdates(vec![child.as_ref().clone()]));
            }
            Decoded::Committed(committed) => {
                for chat in self.state.chats_mut(id) {
                    chat.port
                        .commit(committed.entry.clone(), committed.ancestors.clone());
                }
                if let Some(notice) = &committed.ancestors_notice {
                    self.fan_out(id, || UiEvent::Reply(Reply::Notice(notice.clone())));
                }
            }
            Decoded::Draft(notice) => self.draft_changed(id, &notice),
            Decoded::Tests(notice) => self.tests_changed(id, *notice),
            Decoded::Debug(changed) => self.debug_changed(id, *changed),
            Decoded::Commit(run) => self.commit_changed(id, run),
            Decoded::Replaced => {
                self.look_debug(Some(id));
                self.look_session(id);
                self.swap_bring(id);
                if let Some(bench) = self.tests.benches.get_mut(id) {
                    bench.lost();
                }
                let pane = self
                    .state
                    .panes
                    .iter()
                    .find(|(_, pane)| pane.session() == Some(id))
                    .map(|(pane_id, _)| *pane_id);
                if let Some(pane) = pane {
                    self.resume_into(outbound, pane, id);
                }
            }
            Decoded::Notice(text) => {
                self.fan_out(id, || UiEvent::Reply(Reply::Notice(text.clone())))
            }
            Decoded::Other => {}
        }
    }

    fn heal(&mut self, outbound: &Outbound, id: &SessionId) {
        self.replay_parts.retain(|(session, _), _| session != id);
        self.seq.insert(id.clone(), None);
        self.resume_offsets.remove(id);
        let pane = self
            .state
            .panes
            .iter()
            .find(|(_, pane)| pane.session() == Some(id))
            .map(|(pane_id, _)| *pane_id);
        if let Some(pane_id) = pane {
            self.resume_into(outbound, pane_id, id);
        }
    }

    fn absorb_replay(
        &mut self,
        outbound: &Outbound,
        id: &SessionId,
        replay: &Replay,
        entries: Vec<Entry>,
    ) {
        let key = (id.clone(), replay.child.clone());
        if !replay.last {
            let slot = (self.replay_parts)
                .entry(key)
                .or_insert_with(|| (replay.from, Vec::new()));
            slot.1.extend(entries);
            return;
        }
        let merged;
        let (replay, entries) = match self.replay_parts.remove(&key) {
            Some((from, mut earlier)) => {
                earlier.extend(entries);
                merged = Replay {
                    from,
                    ..replay.clone()
                };
                (&merged, earlier)
            }
            None => (replay, entries),
        };
        let from = replay.from;
        if replay.leaf.is_some() && yi_types::trace::enabled() {
            let mut args = serde_json::Map::new();
            args.insert("session".to_owned(), json!(id.0));
            args.insert(
                "entries".to_owned(),
                json!(from.saturating_add(entries.len() as u64)),
            );
            yi_types::trace::instant("console.replayed", args);
        }
        self.seq.insert(id.clone(), None);
        self.replayed.insert(id.clone());
        if replay.child.is_none() {
            self.absorb_history(outbound, id, &entries, from == 0);
        }
        if let (Some(name), Some(row)) = (&replay.name, self.state.sessions.get_mut(id)) {
            row.name = Some(name.clone());
        }
        for chat in self.state.chats_mut(id) {
            if replay.child.is_none() {
                chat.port.absorb_replay(replay, entries.clone());
            }
            if let Some(stats) = replay.stats.as_ref().filter(|_| replay.child.is_none()) {
                chat.app.seed_ledger(stats);
            }
            if let Some(window) = replay.context_window {
                chat.app.set_context_window(window);
            }
        }
        let child = replay.child.clone();
        match &child {
            Some(child_id) => self.fan_out_child(id, child_id, || {
                UiEvent::Reply(Reply::ChildHistory {
                    child_id: child_id.clone(),
                    entries: entries.clone(),
                })
            }),
            // A replay from the root is the branch as it now stands: the
            // rewound shape resets before it replays.
            None if from == 0 => {
                self.fan_out(id, || UiEvent::Reply(rewound_reply(entries.clone())))
            }
            None => self.fan_out(id, || UiEvent::Reply(Reply::History(entries.clone()))),
        }
    }

    /// Runs on the reply to a resume or a rewind, which the daemon sends after the replay's last
    /// frame: only then is the leaf known and the branch walkable.
    pub(super) fn redraw_branch(&mut self, id: &SessionId) {
        let pruned = self
            .state
            .chats_mut(id)
            .first()
            .and_then(|chat| chat.port.pruned());
        if let Some(entries) = pruned {
            self.fan_out(id, || UiEvent::Reply(rewound_reply(entries.clone())));
        }
    }

    pub(super) fn apply_config(&mut self, id: &SessionId, config: &Config, announce: bool) {
        self.state
            .session_options
            .insert(id.clone(), config.options.clone());
        let Some((provider, model_id)) = &config.model else {
            return;
        };
        let model = yi_tui::model::model_or_stub(provider, model_id);
        let effort = config.effort.unwrap_or_default();
        let changed = self.state.chats_mut(id).iter().any(|chat| {
            let shown = &chat.app.selection;
            !shown.model.provider.is_empty()
                && ((&shown.model.provider, &shown.model.id) != (provider, model_id)
                    || shown.effort != effort)
        });
        let announce = announce && changed;
        for chat in self.state.chats_mut(id) {
            if let Some(window) = config.context_window {
                chat.app.set_context_window(window);
            }
            chat.app.set_model_selector(model.clone(), effort);
        }
        if announce {
            self.fan_out(id, || {
                UiEvent::Reply(Reply::Selected {
                    model: model.clone(),
                    effort,
                })
            });
        }
        self.dirty = true;
    }

    pub(super) fn absorb_result(&mut self, id: &SessionId, result: &Value) {
        let Ok(result) = serde_json::from_value::<acp::ResumeSessionResponse>(result.clone())
        else {
            return;
        };
        let meta = (result.meta.map(Value::Object))
            .and_then(|meta| serde_json::from_value::<yi_types::acp::AcpMeta>(meta).ok());
        if let Some(name) = meta.as_ref().and_then(|meta| meta.yi.name.as_ref())
            && let Some(row) = self.state.sessions.get_mut(id)
        {
            row.name = Some(name.clone());
        }
        let config = config_of(&result.config_options);
        self.apply_config(id, &config, false);
        if meta.as_ref().is_some_and(|meta| meta.yi.running) && !self.state.edged.contains(id) {
            for chat in self.state.chats_mut(id) {
                if !chat.app.is_running() {
                    let _ = chat.events.0.send(UiEvent::Agent(AgentEvent::AgentStart));
                }
            }
        }
        if let Some(start) = meta.as_ref().and_then(|meta| meta.yi.rewriter) {
            self.learn_rewriter(id, start);
        }
        if meta.is_some_and(|meta| meta.yi.suggester) {
            self.learn_suggester(id);
        }
    }

    /// A chat already on the session keeps its draft; the replay that follows resets the
    /// transcript. Any other content gives way to a fresh chat.
    pub(super) fn bind_pane(&mut self, pane_id: PaneId, session: &SessionId) {
        let keep = matches!(
            self.state.panes.get(&pane_id).map(|pane| &pane.content),
            Some(PaneContent::Session { session: Some(bound), chat: Some(_) }) if bound == session
        );
        let fresh = (!keep).then(|| self.chat_for(session));
        let Some(pane) = self.state.panes.get_mut(&pane_id) else {
            return;
        };
        let mut left = None;
        match (&mut pane.content, fresh) {
            (
                PaneContent::Notebook {
                    session: slot,
                    drawn,
                    ..
                },
                _,
            ) => {
                *slot = Some(session.clone());
                *drawn = None;
            }
            (_, Some(chat)) => {
                left = Some(std::mem::replace(
                    &mut pane.content,
                    PaneContent::Session {
                        session: Some(session.clone()),
                        chat: Some(chat),
                    },
                ));
            }
            (_, None) => {}
        }
        pane.scroll_from_bottom = 0;
        match left {
            Some(PaneContent::Session {
                session: Some(old),
                chat: Some(chat),
            }) if old != *session && !self.state.session_visible(&old) => {
                self.state.park(old, chat)
            }
            Some(left) => self.set_aside(left),
            None => {}
        }
        self.state.banner = None;
        self.deliver_orphan_asks(session);
    }

    pub(super) fn resume_into(
        &mut self,
        outbound: &Outbound,
        pane_id: PaneId,
        session: &SessionId,
    ) {
        if yi_types::trace::enabled() {
            let mut args = serde_json::Map::new();
            args.insert("session".to_owned(), json!(session.0));
            yi_types::trace::instant("console.switch", args);
        }
        self.replay_parts.retain(|(id, _), _| id != session);
        // Invariant: replay streams ahead of the resume response, so wipe and bind happen at
        // send time; an offset skips the wipe only for this pane's session or its parked chat.
        let continuous = self
            .state
            .panes
            .get(&pane_id)
            .is_some_and(|pane| pane.session() == Some(session));
        let parked = self.state.parked.contains_key(session);
        let offset = if continuous || parked {
            self.resume_offsets.get(session).copied()
        } else {
            None
        };
        if parked && offset.is_some() {
            self.bind_pane(pane_id, session);
        }
        if offset.is_none() {
            let bound: Vec<PaneId> = self
                .state
                .panes
                .iter()
                .filter(|(id, pane)| **id == pane_id || pane.session() == Some(session))
                .map(|(id, _)| *id)
                .collect();
            for id in bound {
                self.bind_pane(id, session);
            }
        }
        let root = self
            .state
            .sessions
            .get(session)
            .map_or_else(|| self.state.root.clone(), |row| row.root.clone());
        self.state.edged.remove(session);
        self.send_request(
            outbound,
            RequestKind::Resume(session.clone()),
            "session/resume",
            json!({
                "sessionId": session.0,
                "cwd": root,
                "replayFrom": offset.unwrap_or(0),
                "_meta": {"yi": {"replayUpdates": false, "shows": true}},
            }),
        );
    }

    pub(super) fn pump_chats(&mut self, outbound: &Outbound) {
        self.ask_branches(outbound);
        self.ask_commits(outbound);
        let clock = self.clock;
        let ids: Vec<PaneId> = self.state.panes.keys().copied().collect();
        for pane_id in ids {
            let Some(session) =
                self.state
                    .panes
                    .get(&pane_id)
                    .and_then(|pane| match &pane.content {
                        PaneContent::Session { session, .. } => session.clone(),
                        PaneContent::Child { session, .. } => Some(session.clone()),
                        _ => None,
                    })
            else {
                continue;
            };
            let Some(chat) = self
                .state
                .panes
                .get_mut(&pane_id)
                .map(|pane| &mut pane.content)
                .and_then(|content| match content {
                    PaneContent::Session {
                        chat: Some(chat), ..
                    }
                    | PaneContent::Child { chat, .. } => Some(chat.as_mut()),
                    _ => None,
                })
            else {
                continue;
            };
            let _span = yi_types::trace::span("console.chat_tick");
            chat.app.set_clock(clock);
            yi_tui::tick(
                &mut chat.app,
                &mut chat.port,
                &chat.events.1,
                &chat.commands.0,
            );
            if chat.app.take_pending_editor() {
                chat.app
                    .notice("the editor is a pane here: ⌥e opens a file beside the chat");
            }
            let requests = std::mem::take(&mut chat.port.queue);
            let mut commands = Vec::new();
            while let Ok(command) = chat.commands.1.try_recv() {
                commands.push(command);
            }
            let quit = chat.app.take_quit();
            let redraw = chat.app.take_redraw(&mut chat.phase);
            let verdict = match &chat.ask {
                Some(ask) => match ask.reply.try_recv() {
                    Ok(choice) => Some(Some(choice)),
                    Err(TryRecvError::Disconnected) => Some(None),
                    Err(TryRecvError::Empty) => None,
                },
                None => None,
            };
            let answered = verdict.and_then(|choice| chat.ask.take().map(|ask| (ask, choice)));
            if quit {
                self.leave(outbound, Action::Quit);
            }
            if redraw {
                self.dirty = true;
            }
            if let Some((ask, choice)) = answered {
                self.answer_ask(outbound, ask, choice);
            }
            for request in requests {
                self.send_port_request(outbound, pane_id, &session, request);
            }
            for command in commands {
                self.send_command(outbound, &session, command);
            }
        }
    }

    pub(super) fn send_command(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        command: Command,
    ) {
        let id = session.0.as_str();
        match command {
            Command::Prompt(text) => {
                let blocks = [json!({"type": "text", "text": text})];
                self.send_prompt(outbound, json!({"sessionId": id, "prompt": blocks}));
            }
            Command::Steer(text) => {
                self.expect_chime(id, &text);
                let params = json!({"sessionId": id, "text": text});
                self.send_request(outbound, RequestKind::Steer(None), "_yi/steer", params);
            }
            Command::Unsteer(text) => {
                let taken_back = |(at, said, _): &(SessionId, String, bool)| {
                    at == session && *said == text
                };
                if let Some(at) = self.chime.waiting.iter().rposition(taken_back) {
                    self.chime.waiting.remove(at);
                }
                self.send_request(
                    outbound,
                    RequestKind::Steer(Some((session.clone(), text.clone()))),
                    "_yi/unsteer",
                    json!({"sessionId": id, "text": text}),
                );
            }
            Command::PromptImages(text, images) => {
                self.send_prompt(outbound, prompt_images_params(id, &text, &images));
            }
            Command::SteerImages(text, images) => {
                self.expect_chime(id, &text);
                let params = steer_images_params(id, &text, &images);
                self.send_request(outbound, RequestKind::Steer(None), "_yi/steer", params);
            }
            Command::Abort | Command::InterruptToSend => self.send_request(
                outbound,
                RequestKind::Cancel,
                "session/cancel",
                json!({"sessionId": id, "_meta": {"yi": {"sendQueued": matches!(command, Command::InterruptToSend)}}}),
            ),
            Command::StopChild(child) => self.send_request(
                outbound,
                RequestKind::Steer(None),
                "_yi/child_abort",
                json!({"sessionId": id, "childId": child}),
            ),
            Command::ChildHistory(child) => self.send_request(
                outbound,
                RequestKind::Steer(None),
                "_yi/child_replay",
                json!({"sessionId": id, "childId": child}),
            ),
            Command::Rewrite { ask, length, draft } => {
                self.send_rewrite(outbound, session, (ask, length, draft));
            }
            Command::RewriteLength(length) => {
                self.send_rewrite_length(outbound, session, length);
            }
            Command::Recap { ask, auto } => {
                self.ask_recap(outbound, session, Some(ask), auto);
            }
            Command::Suggest { ask } => self.send_suggest(outbound, session, ask),
            Command::Slash(line) => self.send_request(
                outbound,
                RequestKind::Slash(session.clone()),
                "_yi/slash",
                json!({"sessionId": id, "line": line}),
            ),
            Command::Answer {
                child_id,
                question,
                text,
            } => self.send_request(
                outbound,
                RequestKind::Slash(session.clone()),
                "_yi/child_answer",
                json!({"sessionId": id, "childId": child_id, "questionId": question, "text": text}),
            ),
            Command::KeepSecret { name, value } => self.send_request(
                outbound,
                RequestKind::Secret(session.clone()),
                "_yi/secret",
                json!({"sessionId": id, "name": name.as_str(), "value": value.expose()}),
            ),
            Command::SummarizeBranch(_) | Command::Shutdown => {}
        }
    }

    pub(super) fn send_port_request(
        &mut self,
        outbound: &Outbound,
        pane_id: PaneId,
        session: &SessionId,
        request: PortRequest,
    ) {
        if !self.connected() {
            return self.note("not connected — command not sent");
        }
        let id = session.0.as_str();
        match request {
            PortRequest::New => {
                let root = self.state.root.clone();
                self.new_session_into(outbound, pane_id, root);
            }
            PortRequest::Rewind(entry_id) => self.send_request(
                outbound,
                RequestKind::Rewind(session.clone()),
                "_yi/rewind",
                json!({"sessionId": id, "entryId": entry_id}),
            ),
            PortRequest::RewindFiles(entry_id) => self.send_request(
                outbound,
                RequestKind::Rewind(session.clone()),
                "_yi/rewind",
                json!({"sessionId": id, "entryId": entry_id, "files": true}),
            ),
            PortRequest::Undo => self.send_request(
                outbound,
                RequestKind::Slash(session.clone()),
                "_yi/slash",
                json!({"sessionId": id, "line": "undo"}),
            ),
            PortRequest::Slash(line) => self.send_request(
                outbound,
                RequestKind::Slash(session.clone()),
                "_yi/slash",
                json!({"sessionId": id, "line": line}),
            ),
            PortRequest::Select(model, effort) => {
                let value = format!("{}/{}", model.provider, model.id);
                drop(model);
                self.send_request(
                    outbound,
                    RequestKind::SetConfig(session.clone()),
                    "session/set_config_option",
                    json!({"sessionId": id, "configId": "model", "type": "id", "value": value}),
                );
                self.send_request(
                    outbound,
                    RequestKind::SetConfig(session.clone()),
                    "session/set_config_option",
                    json!({"sessionId": id, "configId": "thought_level", "type": "id", "value": effort.to_string()}),
                );
            }
            PortRequest::Plan => self.send_request(
                outbound,
                RequestKind::Plan(session.clone()),
                "_yi/plan",
                json!({"sessionId": id}),
            ),
        }
    }

    pub(super) fn chat_event(&mut self, event: CtEvent) {
        self.dirty = true;
        if let CtEvent::Paste(text) = &event
            && (self.browser_paste(text) || self.terminal_paste(text))
        {
            return;
        }
        if let Some(chat) = self.focused_chat() {
            let enter = matches!(event, CtEvent::Key(key) if key.code == KeyCode::Enter);
            let drafted = enter && !chat.app.composer_text().is_empty();
            handle_terminal_event(&mut chat.app, &chat.commands.0, event);
            let sent = drafted && chat.app.composer_text().is_empty();
            if let Some(pane) = self.state.focused_pane_mut()
                && sent
            {
                pane.scroll_from_bottom = 0;
            }
            return;
        }
        if let CtEvent::Key(KeyEvent {
            code: KeyCode::Enter,
            ..
        }) = event
        {
            if self.connected() {
                self.note("no session in this pane — enter on a sidebar row first");
            } else {
                self.note("not connected — prompt not sent");
            }
        }
    }
}

/// A prompt's params, kept to send again on the next link: its `requestId` makes that safe.
#[derive(Clone, PartialEq, Eq)]
pub struct Resend(Value);

impl std::fmt::Debug for Resend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Resend")
    }
}

impl App {
    fn send_prompt(&mut self, outbound: &Outbound, mut params: Value) {
        if params.pointer("/_meta/yi/requestId").is_none() {
            let (pid, now) = (std::process::id(), yi_types::trace::now_us());
            let id = format!("console-{pid}-{now}-{}", self.next_request);
            params["_meta"] = json!({"yi": {"requestId": id}});
            if let (Some(session), Some(text)) = (
                params["sessionId"].as_str(),
                params["prompt"][0]["text"].as_str(),
            ) {
                self.expect_chime(session, text);
            }
        }
        let kind = RequestKind::Prompt(Resend(params.clone()));
        self.send_request(outbound, kind, "session/prompt", params);
    }

    fn expect_chime(&mut self, session: &str, text: &str) {
        let waiting = (SessionId(session.to_owned()), text.to_owned(), false);
        self.chime.waiting.push(waiting);
    }

    /// Invariant: a wait outlives one run that did not carry it, since a steer the ending run
    /// never read opens the next; an aborted run ends its waits without a chime.
    fn chime_for(&mut self, ended: &SessionId, messages: &[AgentMessage], aborted: bool) -> bool {
        let mut answered = false;
        self.chime.waiting.retain_mut(|(session, text, missed)| {
            if session != ended {
                return true;
            }
            let carried = messages.iter().any(|message| {
                matches!(message, AgentMessage::User { .. }) && message.plain_text() == *text
            });
            answered |= carried;
            !carried && !std::mem::replace(missed, true)
        });
        self.chime.due |= self.state.sound && answered && !aborted;
        answered
    }

    pub(super) fn park_prompts(&mut self) {
        self.lose_debug();
        self.lose_commits();
        (self.pending).retain(|_, pending| matches!(pending.kind, RequestKind::Prompt(_)));
        self.lose_drafts();
    }

    /// The prompts a lost link left unanswered, in send order, each under its first request id.
    pub(super) fn resend_prompts(&mut self, outbound: &Outbound) {
        let lost =
            (self.pending).extract_if(|_, pending| matches!(pending.kind, RequestKind::Prompt(_)));
        let mut lost: Vec<_> = lost.collect();
        lost.sort_by_key(|(id, _)| id.0);
        for (_, pending) in lost {
            if let RequestKind::Prompt(Resend(params)) = pending.kind {
                self.send_prompt(outbound, params);
            }
        }
    }
}

fn prompt_images_params(id: &str, text: &str, images: &[yi_tui::clipboard::ClipImage]) -> Value {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    blocks.extend(images.iter().map(image_block));
    json!({"sessionId": id, "prompt": blocks})
}

fn steer_images_params(id: &str, text: &str, images: &[yi_tui::clipboard::ClipImage]) -> Value {
    json!({"sessionId": id, "text": text, "prompt": images.iter().map(image_block).collect::<Vec<_>>()})
}

fn image_block(image: &yi_tui::clipboard::ClipImage) -> Value {
    json!({"type": "image", "mimeType": image.mime_type, "data": image.data})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Zone;
    use yi_types::subagent::{ChildActivity, ChildId};

    /// Dies with a parent's resume missing its first chunk after a child's replay streamed
    /// between its frames, or with a cut stream's chunk drawn into the resume that healed it.
    #[test]
    fn a_replay_chunk_merges_only_into_its_own_stream() {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let session = SessionId("s-a".to_owned());
        let chat = app.make_chat(&session);
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-replay-parts.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        let absorb =
            |app: &mut App, from, last, child: Option<&str>, id: &str, parent: Option<&str>| {
                let replay = Replay {
                    from,
                    last,
                    leaf: Some(id.to_owned()),
                    name: None,
                    goal: None,
                    todos: None,
                    context_window: None,
                    child: child.map(str::to_owned),
                    stats: None,
                };
                let entry = Entry::ModelChange {
                    id: id.to_owned(),
                    provider: "faux".to_owned(),
                    model_id: "faux-1".to_owned(),
                    parent_id: parent.map(str::to_owned),
                    seq: 0,
                    timestamp: 0,
                };
                app.absorb_replay(&outbound, &session, &replay, vec![entry]);
            };
        absorb(&mut app, 0, false, None, "a", None);
        absorb(&mut app, 0, true, Some("c1"), "x", None);
        absorb(&mut app, 1, true, None, "b", Some("a"));
        absorb(&mut app, 0, false, None, "stale", None);
        let drawn = |app: &mut App| -> Vec<String> {
            let chats = app.state.chats_mut(&session);
            let port = chats.first().map(|chat| chat.port.drawn());
            let ids = port.unwrap_or_default().into_iter().map(Entry::id);
            ids.map(str::to_owned).collect()
        };
        assert_eq!(drawn(&mut app), ["a", "b"]);
        app.heal(&outbound, &session);
        absorb(&mut app, 0, true, None, "c", None);
        assert_eq!(drawn(&mut app), ["c"]);
    }

    /// Dies with a pasted screenshot missing from the prompt or steer request the agent reads:
    /// the agent reads `type`, `mimeType` and `data` of each image block, so a drifted key drops it.
    #[test]
    fn a_pasted_image_rides_the_prompt_and_the_steer_request() {
        let image = yi_tui::clipboard::ClipImage {
            mime_type: "image/png".to_owned(),
            data: "iVBORw0KGgo=".to_owned(),
        };
        let wanted = json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="});
        let prompt = prompt_images_params("s1", "look", std::slice::from_ref(&image));
        assert_eq!(prompt["prompt"][0], json!({"type": "text", "text": "look"}));
        assert_eq!(prompt["prompt"][1], wanted);
        let steer = steer_images_params("s1", "look", &[image]);
        assert_eq!(steer["text"], "look");
        assert_eq!(steer["prompt"][0], wanted);
    }

    /// Dies with Tab leaving a drawn gray ending in place and moving focus out of the chat, or
    /// with Tab held in the chat by a ghost nobody sees once the draft ends in a space.
    #[test]
    fn tab_fills_a_drawn_gray_suggestion_and_otherwise_switches_zones() {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.state.title = None;
        app.state.zone = Zone::Panes;
        let session = SessionId("s-a".to_owned());
        let mut chat = app.make_chat(&session);
        let mut words = yi_tui::assist::Words::default();
        words.learn("zzqhello");
        let settings = yi_tui::assist::AssistSettings::DEFAULT;
        let words = std::sync::Arc::new(std::sync::OnceLock::from(words));
        chat.app
            .set_assist(yi_tui::assist::Assist::new(settings, None, words));
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::Session {
                session: Some(session),
                chat: Some(chat),
            };
        }
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-tab-ghost.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        let press = |app: &mut App, code| {
            app.handle_event(
                &outbound,
                CtEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            );
        };
        let text = |app: &mut App| {
            app.focused_chat()
                .map(|chat| chat.app.composer_text())
                .unwrap_or_default()
        };
        for ch in ['z', 'z', 'q', 'h'] {
            press(&mut app, KeyCode::Char(ch));
        }
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.state.zone, Zone::Panes);
        assert_eq!(text(&mut app), "zzqhello ");
        press(&mut app, KeyCode::Tab);
        assert_ne!(
            app.state.zone,
            Zone::Panes,
            "nothing is drawn, so Tab leaves the chat"
        );
        assert_eq!(text(&mut app), "zzqhello ");
    }

    /// Dies with `w` doing nothing after ↓ ran past the last file or a scope switch shortened
    /// the list, while the `▸` still sat on a file; then with every blame error read as uncommitted.
    #[test]
    fn why_asks_for_the_marked_file_and_its_rows_say_why_a_chain_is_missing() {
        use crate::model::{FileDiff, ReviewScope};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let session = SessionId("s-a".to_owned());
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::SessionDiff {
                session: session.clone(),
                scope: ReviewScope::Session,
                drawn: None,
                ui: Box::default(),
            };
        }
        let diff = app.state.diffs.entry(session.clone()).or_default();
        for path in ["src/a.rs", "src/b.rs"] {
            let patch = format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1,2 @@\n line\n+added\n");
            let file = FileDiff {
                patch,
                added: 1,
                removed: 0,
                tracked: true,
                serving: None,
                turn: 0,
            };
            diff.files.push((path.to_owned(), file));
        }
        let key = |app: &mut App, code: KeyCode| {
            app.review_key(KeyEvent::new(code, KeyModifiers::NONE));
        };
        let asked = |app: &mut App| {
            app.state
                .diffs
                .get_mut(&session)
                .and_then(|diff| diff.why_due.take())
                .map(|(path, _)| path)
        };
        for _ in 0..3 {
            key(&mut app, KeyCode::Down);
        }
        key(&mut app, KeyCode::Char('w'));
        assert_eq!(asked(&mut app).as_deref(), Some("src/b.rs"), "past the end");
        for _ in 0..3 {
            key(&mut app, KeyCode::Char('s'));
        }
        key(&mut app, KeyCode::Char('w'));
        assert_eq!(
            asked(&mut app).as_deref(),
            Some("src/a.rs"),
            "a scope switch"
        );

        let mut answers = vec![
            serde_json::json!({"line": 2, "uncommitted": true}),
            serde_json::json!({"line": 40, "error": "git blame failed: fatal: file src/a.rs has only 3 lines"}),
        ];
        answers.extend((3..9).map(
            |n| serde_json::json!({"line": n * 10, "commit": "1a2b3c4d5e6f", "subject": "Add a"}),
        ));
        let reply = serde_json::json!({"path": "src/a.rs", "cap": 8, "unasked": [90, 120], "answers": answers});
        app.absorb_why(&session, &reply);
        let (_, lines) = crate::render::review_view(
            app.state.diffs.get(&session),
            ReviewScope::Session,
            "",
            200,
            &theme,
        );
        let rows: Vec<String> = lines.iter().map(ToString::to_string).collect();
        for row in [
            "  ↳ L2 not committed yet, so no chain",
            "  ↳ L40 no chain: git blame failed: fatal: file src/a.rs has only 3 lines",
            "  […] 8 of 10 hunks asked (_yi/why answers 8 a call); the next: yi why src/a.rs:90",
        ] {
            assert!(rows.iter().any(|drawn| drawn == row), "{row}\n{rows:#?}");
        }
    }

    fn update(id: usize, status: ChildStatus) -> ChildUpdate {
        ChildUpdate {
            id: ChildId(format!("sub-{id}")),
            name: format!("child {id}"),
            status,
            activity: ChildActivity::Waiting,
            tool_use_count: 0,
            token_count: 0,
            cost: None,
            answer_preview: None,
            error: None,
            exit: None,
            flag: None,
            session: None,
            role: None,
            task: None,
            elapsed_ms: None,
        }
    }

    /// Guards the row cache: row thirty-three was dropped without a word, and a child retired
    /// before the console saw it run was given a row nothing would ever update again.
    #[test]
    fn a_child_first_seen_at_its_end_gets_no_row_and_row_thirty_three_is_kept() {
        let mut rows = Vec::new();
        let mut evicted = BTreeSet::new();
        keep_child_row(&mut rows, &mut evicted, &update(99, ChildStatus::Error));
        assert!(
            rows.is_empty(),
            "a retired stranger leaves no row: {rows:?}"
        );
        for id in 0..CHILD_ROW_CAP {
            keep_child_row(&mut rows, &mut evicted, &update(id, ChildStatus::Running));
        }
        keep_child_row(&mut rows, &mut evicted, &update(5, ChildStatus::Completed));
        assert_eq!(rows.len(), CHILD_ROW_CAP, "an update replaces its own row");
        keep_child_row(&mut rows, &mut evicted, &update(32, ChildStatus::Running));
        assert_eq!(rows.len(), CHILD_ROW_CAP);
        assert!(
            rows.iter().any(|row| row.id.as_str() == "sub-32"),
            "{rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row.id.as_str() == "sub-5"),
            "the finished row made way, not a running one: {rows:?}"
        );
        assert!(rows.iter().any(|row| row.id.as_str() == "sub-0"));
    }

    /// Dies with a pane painting each network burst whole, or with the console sleeping while
    /// a paced reveal is behind: either way a reply streamed at 28 fps in 2-row lurches.
    #[test]
    fn a_pane_revealing_a_reply_wakes_the_console_every_frame()
    -> Result<(), Box<dyn std::error::Error>> {
        use yi_types::event::{AgentEvent, AssistantMessageEvent};
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.state.chat_pace = 100;
        let session = SessionId("s-a".to_owned());
        let chat = app.make_chat(&session);
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        assert!(
            crate::chat_wake(&app) > yi_tui::reveal::FRAME,
            "nothing to reveal yet"
        );
        let partial = serde_json::from_value(json!({
            "role": "assistant",
            "content": [{"type": "text", "text": "One paragraph.\n\nAnd a second one, still arriving"}],
            "api": "faux", "provider": "faux", "model": "faux-1",
            "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
                      "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
            "stopReason": "stop", "timestamp": 0
        }))?;
        let chat = app
            .state
            .chats_mut(&session)
            .into_iter()
            .next()
            .ok_or("no chat")?;
        chat.app.reduce_agent(AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::Start { partial },
        });
        assert!(
            crate::chat_wake(&app) <= yi_tui::reveal::FRAME,
            "a reveal behind its text sleeps {:?}, past one {:?} frame",
            crate::chat_wake(&app),
            yi_tui::reveal::FRAME
        );
        Ok(())
    }

    /// Dies with the console chat's status row naming only the lane's repo: no session id (the
    /// title above carries the name, not the id) and no branch.
    #[test]
    fn a_lane_chat_status_row_labels_the_session_id_and_the_branch()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-console-status-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".git"))?;
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/yi/lane-branch\n")?;
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let session = SessionId("01a1af4a-dce0-7a45-8a37-173c4f977fca".to_owned());
        app.state.upsert_row(crate::model::SessionRow {
            id: session.clone(),
            root: "/r".to_owned(),
            status: crate::model::SessionStatus::Idle,
            attached: true,
            name: Some("alpha".to_owned()),
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        });
        let chat = app.make_chat(&session);
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        for chat in app.state.chats_mut(&session) {
            chat.app
                .set_workdir(dir.display().to_string(), Some("yi".to_owned()));
        }
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 30))?;
        terminal.draw(|frame| {
            let mut view = crate::render::compute_view(&mut app, frame.area(), &theme);
            crate::render::render(&mut app, frame, &mut view, &theme);
        })?;
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                    .collect()
            })
            .collect();
        std::fs::remove_dir_all(&dir)?;
        let row = rows
            .iter()
            .find(|row| row.contains("worktree yi"))
            .ok_or_else(|| format!("no status row: {rows:#?}"))?;
        assert!(
            row.contains("session ") && row.contains("4f977fca"),
            "{row}"
        );
        assert!(row.contains("branch ⎇ yi/lane-branch"), "{row}");
        Ok(())
    }

    /// Dies with the mark gone from every chat pane but the focused one, or with an unfocused
    /// pane retransmitting its orb or waking the loop every frame: only the focused pane animates.
    #[test]
    fn every_drawn_chat_pane_places_its_own_mark() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.kitty = true;
        let left = app.state.focused_pane_id().ok_or("a pane")?;
        let right = app
            .state
            .split_focused(ratatui::layout::Direction::Horizontal)
            .ok_or("no split")?;
        for (pane, id) in [(left, "s-a"), (right, "s-b")] {
            let session = SessionId(id.to_owned());
            let chat = app.make_chat(&session);
            if let Some(slot) = app.state.panes.get_mut(&pane) {
                slot.content = PaneContent::Session {
                    session: Some(session),
                    chat: Some(chat),
                };
            }
        }
        if let Some(tab) = app.state.tab_mut() {
            tab.layout.focus_pane(left);
        }
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30))?;
        let mut out = Vec::new();
        let mut owners = std::collections::HashMap::new();
        crate::present(&mut app, &mut terminal, &theme, &mut owners, &mut out)?;
        let written = String::from_utf8_lossy(&out);
        let orb_ids = |pane| {
            owners
                .get(&pane)
                .and_then(|(_, slot)| *slot)
                .map(crate::app::ids::orb_ids)
        };
        for pane in [left, right] {
            let placed = orb_ids(pane)
                .unwrap_or_default()
                .iter()
                .any(|id| written.contains(&format!("a=p,i={id},")));
            assert!(placed, "pane {} has no mark: {written:?}", pane.raw());
        }
        let right_chat = app
            .state
            .chats_mut(&SessionId("s-b".to_owned()))
            .into_iter()
            .next()
            .ok_or("no chat")?;
        right_chat
            .app
            .reduce_agent(yi_types::event::AgentEvent::AgentStart);
        std::thread::sleep(yi_tui::orb::FRAME * 2);
        out.clear();
        let right_ids = orb_ids(right).ok_or("no slot")?;
        crate::present(&mut app, &mut terminal, &theme, &mut owners, &mut out)?;
        let written = String::from_utf8_lossy(&out);
        for id in right_ids {
            assert!(
                !written.contains(&format!("a=t,i={id},")),
                "the unfocused pane retransmitted its mark: {written:?}"
            );
            assert!(
                !written.contains(&format!("a=p,i={id},")),
                "the unfocused pane re-placed its mark: {written:?}"
            );
        }
        assert!(
            crate::chat_wake(&app) > yi_tui::orb::FRAME,
            "an unfocused running pane wakes the loop in {:?}, inside one {:?} frame",
            crate::chat_wake(&app),
            yi_tui::orb::FRAME
        );
        Ok(())
    }

    /// Dies with the chat's orb frozen mid-morph: a loop step that drew no text ran no image
    /// tick, so the orb moved only on steps that happened to repaint.
    #[test]
    fn a_step_that_draws_no_text_still_advances_the_chat_orb_inside_its_own_update()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.kitty = true;
        app.state.zone = crate::model::Zone::Panes;
        let session = SessionId("s-a".to_owned());
        let chat = app.make_chat(&session);
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        let chat = app
            .state
            .chats_mut(&session)
            .into_iter()
            .next()
            .ok_or("no chat")?;
        chat.app
            .reduce_agent(yi_types::event::AgentEvent::AgentStart);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30))?;
        let mut scheduler = yi_tui::frame::FrameScheduler::default();
        scheduler.request();
        let mut owners = std::collections::HashMap::new();
        let mut out = Vec::new();
        let mut step = |out: &mut Vec<u8>| {
            crate::step_frame(
                &mut app,
                &mut terminal,
                &mut scheduler,
                &mut owners,
                out,
                || {},
            )
        };
        step(&mut out)?;
        out.clear();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while out.is_empty() {
            if std::time::Instant::now() > deadline {
                return Err("2 s of text-free steps never advanced the orb".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            step(&mut out)?;
        }
        let written = String::from_utf8_lossy(&out);
        assert!(
            written.starts_with("\x1b[?2026h") && written.ends_with("\x1b[?2026l"),
            "the image work is one update of its own: {written:?}"
        );
        assert!(
            written.contains(",a=t,") && written.contains("\x1b_Ga=p,"),
            "the next orb frame is sent and placed: {written:?}"
        );
        Ok(())
    }

    /// Dies with the white page still over a tool picture in the console: on a kitty terminal the
    /// chat pane draws placeholder cells, sends the picture's own PNG under its image id, and
    /// opens no page for it.
    #[test]
    fn a_kitty_picture_in_a_chat_pane_draws_placeholders_and_sends_its_png()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.kitty = true;
        app.state.zone = crate::model::Zone::Panes;
        let session = SessionId("s-pic".to_owned());
        let mut chat = app.make_chat(&session);
        let recorded = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tui/tests/fixtures/sessions/01a24cbc.jsonl"
        );
        let entries: Vec<Entry> = std::fs::read_to_string(recorded)?
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        chat.app.apply(Reply::History(entries));
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))?;
        let mut owners = std::collections::HashMap::new();
        let mut out = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !String::from_utf8_lossy(&out).contains("a=p,U=1,i=") {
            if std::time::Instant::now() > deadline {
                return Err("5 s of frames never sent the picture".into());
            }
            out.clear();
            crate::present(&mut app, &mut terminal, &theme, &mut owners, &mut out)?;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let written = String::from_utf8_lossy(&out).into_owned();
        assert!(written.contains("f=100,a=t,i="), "{written:.120}");
        let cells: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(
            cells.contains('\u{10EEEE}'),
            "no placeholder cells on screen"
        );
        assert!(
            app.state.chat_page.is_none(),
            "a page was opened for the picture"
        );
        Ok(())
    }

    fn ended(seq: usize, text: &str, reason: Option<RunEnd>) -> Result<Value, serde_json::Error> {
        let event = AgentEvent::AgentEnd {
            messages: vec![AgentMessage::user_input_with_images(text, Vec::new())],
            reason,
        };
        Ok(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s1",
                "update": {"sessionUpdate": "_yi/event", "seq": seq,
                           "event": serde_json::to_value(event)?},
            },
        }))
    }

    /// Dies with the chime on every run's end (a tick's, a goal step's, another console's), on
    /// none, on an Esc-cut run, silent for the steer it sent, or ignoring `console.sound`.
    #[test]
    fn a_finished_run_chimes_only_for_a_prompt_typed_here() -> Result<(), serde_json::Error> {
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-chime-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        let prompt = || Command::Prompt("fix it".to_owned());
        let steer = || Command::Steer("faster".to_owned());
        let unsteer = Command::Unsteer("faster".to_owned());
        let aborted = Some(RunEnd::Aborted);
        for (name, sound, typed, runs) in [
            (
                "a prompt",
                true,
                vec![prompt()],
                vec![("fix it", None, true)],
            ),
            (
                "sound off",
                false,
                vec![prompt()],
                vec![("fix it", None, false)],
            ),
            (
                "Esc sends the steer",
                true,
                vec![prompt(), steer()],
                vec![("fix it", aborted.clone(), false), ("faster", None, true)],
            ),
            (
                "a steer taken back",
                true,
                vec![prompt(), steer(), unsteer],
                vec![("faster", None, false)],
            ),
            (
                "behind one tick",
                true,
                vec![prompt()],
                vec![("a tick", None, false), ("fix it", None, true)],
            ),
            (
                "missed twice",
                true,
                vec![prompt()],
                vec![
                    ("a tick", None, false),
                    ("a tick", None, false),
                    ("fix it", None, false),
                ],
            ),
        ] {
            let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::Ansi16, true);
            let mut app = App::new("/repo".to_owned(), theme);
            app.state.sound = sound;
            let session = SessionId("s1".to_owned());
            for command in typed {
                app.send_command(&outbound, &session, command);
            }
            for (seq, (ran, reason, want)) in runs.into_iter().enumerate() {
                let frame = ended(seq + 1, ran, reason)?;
                app.reduce_client(&outbound, crate::client::ClientEvent::Frame(frame));
                assert_eq!(
                    std::mem::take(&mut app.chime.due),
                    want,
                    "{name}: run {ran:?}"
                );
            }
        }
        Ok(())
    }
}
