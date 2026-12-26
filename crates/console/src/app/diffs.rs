use std::time::{Duration, Instant};

use agent_client_protocol_schema::v2 as acp;
use ratatui::layout::Direction;
use serde_json::{Value, json};
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Content};

use crate::client::Outbound;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{FileDiff, PaneContent, SessionId};

use super::notebook::apply_notebook;
use super::{App, RequestKind};

pub(crate) const NOTEBOOK_IDLE: Duration = Duration::from_secs(20);
const NOTEBOOK_SHARE: f32 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SideKind {
    Notebook,
    Diff,
}

pub(super) fn path_of_patch(patch: &str) -> Option<String> {
    patch
        .lines()
        .find_map(|line| line.strip_prefix("+++ b/"))
        .map(str::to_owned)
}

pub(super) fn replayed_updates(message: &AgentMessage) -> Vec<acp::SessionUpdate> {
    match message {
        AgentMessage::Assistant { content, .. } => content
            .iter()
            .filter_map(|block| match block {
                Content::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } => Some(acp::SessionUpdate::ToolCallUpdate(
                    acp::ToolCallUpdate::new(id.as_str())
                        .title(name.clone())
                        .raw_input(Value::Object(arguments.clone())),
                )),
                _ => None,
            })
            .collect(),
        AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            content,
            details,
            ..
        } => {
            let plots: Option<Vec<acp::ToolCallContent>> = (tool_name == "ipython").then(|| {
                (content.iter())
                    .filter_map(|block| match block {
                        Content::Image { data, mime_type } => Some(acp::ContentBlock::Image(
                            acp::ImageContent::new(data.clone(), mime_type.clone()),
                        )),
                        _ => None,
                    })
                    .map(acp::ToolCallContent::from)
                    .collect()
            });
            vec![acp::SessionUpdate::ToolCallUpdate(
                acp::ToolCallUpdate::new(tool_call_id.as_str())
                    .status(acp::ToolCallStatus::Completed)
                    .raw_output(details.clone())
                    .content(plots),
            )]
        }
        _ => Vec::new(),
    }
}

fn side_session(content: &PaneContent) -> Option<&SessionId> {
    match content {
        PaneContent::Notebook { session, .. } => session.as_ref(),
        PaneContent::SessionDiff { session, .. } => Some(session),
        _ => None,
    }
}

impl App {
    /// Invariant: every write to a session's diff comes through here, so its revision is what
    /// tells a drawn Review its rows went stale.
    pub(super) fn diff_mut(&mut self, session: &SessionId) -> &mut crate::model::SessionDiff {
        let diff = self.state.diffs.entry(session.clone()).or_default();
        diff.rev = diff.rev.wrapping_add(1);
        diff
    }

    pub(super) fn absorb_edit(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        update: &acp::SessionUpdate,
    ) {
        if let Some(path) = self.record_edit(session, update, None) {
            self.track(outbound, session, vec![path], true);
        }
    }

    /// `replayed` is the turn a replayed edit ran in; a live edit takes the console's own turn
    /// and the todo running now.
    fn record_edit(
        &mut self,
        session: &SessionId,
        update: &acp::SessionUpdate,
        replayed: Option<u64>,
    ) -> Option<String> {
        let acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate {
            raw_output: agent_client_protocol_schema::MaybeUndefined::Value(details),
            ..
        }) = update
        else {
            return None;
        };
        let patch = details.get("patch").and_then(Value::as_str)?;
        let path = path_of_patch(patch)?;
        let count = |key: &str| details.get(key).and_then(Value::as_u64).unwrap_or(0);
        let file = FileDiff {
            patch: patch.to_owned(),
            added: count("added"),
            removed: count("removed"),
            tracked: false,
            serving: replayed.map_or_else(|| self.serving(session), |_| None),
            turn: replayed
                .unwrap_or_else(|| self.state.diffs.get(session).map_or(0, |diff| diff.turn)),
        };
        self.diff_mut(session).insert(path.clone(), file);
        if replayed.is_none() {
            self.yi_wrote(&path);
        }
        Some(path)
    }

    fn track(&mut self, outbound: &Outbound, session: &SessionId, paths: Vec<String>, open: bool) {
        let root = self.root_of(session);
        if self.connected() {
            self.send_request(
                outbound,
                RequestKind::Tracked(session.clone(), paths.clone(), open),
                "_yi/tracked",
                json!({"sessionId": session.0, "root": root, "paths": paths}),
            );
        }
        self.dirty = true;
    }

    /// Replay entries are whole messages, so they fill the Notebook and Review as live frames do;
    /// `full`, a replay from entry 0, is the branch as it stands and restarts the Notebook.
    pub(super) fn absorb_history(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        entries: &[Entry],
        full: bool,
    ) {
        let kept = self.state.diffs.get(session).filter(|_| !full);
        let mut turn = kept.map_or(0, |diff| diff.turn);
        if full && self.state.notebooks.remove(session).is_some() {
            self.redraw_notebooks(session, true);
        }
        let mut edited = std::collections::BTreeSet::new();
        for entry in entries {
            let Entry::Message {
                message, timestamp, ..
            } = entry
            else {
                continue;
            };
            if let AgentMessage::User { attribution, .. } = message
                && attribution.reads_as_typed(*timestamp)
            {
                turn = turn.saturating_add(1);
            }
            for update in replayed_updates(message) {
                self.absorb_review(session, &update);
                edited.extend(self.record_edit(session, &update, Some(turn)));
                self.fill_notebook(session, &update);
            }
        }
        if self.state.diffs.contains_key(session) {
            self.diff_mut(session).turn = turn;
        }
        if !edited.is_empty() {
            self.track(outbound, session, edited.into_iter().collect(), false);
        }
    }

    pub(super) fn absorb_tracked(
        &mut self,
        session: &SessionId,
        paths: &[String],
        result: &Value,
        open: bool,
    ) {
        let flags = result.get("tracked").and_then(Value::as_array);
        let mut any = false;
        if self.state.diffs.contains_key(session) {
            let diff = self.diff_mut(session);
            for (index, path) in paths.iter().enumerate() {
                let tracked = flags
                    .and_then(|flags| flags.get(index))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(file) = diff.file_mut(path) {
                    file.tracked = tracked;
                    any |= tracked;
                }
            }
        }
        if any && open {
            self.maybe_open_side(session, SideKind::Diff);
        }
        self.dirty = true;
    }

    pub(super) fn absorb_kernel(&mut self, session: &SessionId, update: &acp::SessionUpdate) {
        if let acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate {
            title: agent_client_protocol_schema::MaybeUndefined::Value(title),
            ..
        }) = update
            && title == "ipython"
        {
            self.maybe_open_side(session, SideKind::Notebook);
        }
    }

    pub(super) fn fill_notebook(&mut self, session: &SessionId, update: &acp::SessionUpdate) {
        if matches!(update, acp::SessionUpdate::ToolCallUpdate(_))
            && apply_notebook(
                self.state.notebooks.entry(session.clone()).or_default(),
                update,
            )
        {
            self.redraw_notebooks(session, false);
        }
    }

    fn redraw_notebooks(&mut self, session: &SessionId, reset: bool) {
        for (pane_id, pane) in &mut self.state.panes {
            if pane.session() == Some(session)
                && let PaneContent::Notebook { drawn, .. } = &mut pane.content
            {
                *drawn = None;
                if reset {
                    pane.scroll_from_bottom = 0;
                }
                if let Some(seen) = self.auto_notebooks.get_mut(pane_id) {
                    *seen = Instant::now();
                }
            }
        }
    }

    pub(super) fn root_of(&self, session: &SessionId) -> String {
        self.state
            .sessions
            .get(session)
            .map_or_else(|| self.state.root.clone(), |row| row.root.clone())
    }

    fn maybe_open_side(&mut self, session: &SessionId, kind: SideKind) {
        if !self.state.auto_side || self.state.side_opened.contains(session) {
            return;
        }
        let Some(tab) = self.state.tab() else {
            return;
        };
        let ids = tab.layout.pane_ids();
        let panes = &self.state.panes;
        if ids
            .iter()
            .filter_map(|id| panes.get(id))
            .any(|pane| side_session(&pane.content) == Some(session))
        {
            self.state.side_opened.insert(session.clone());
            return;
        }
        let home = ids.iter().copied().find(|id| {
            panes.get(id).is_some_and(|pane| {
                matches!(&pane.content, PaneContent::Session { session: Some(bound), .. } if bound == session)
            })
        });
        let Some(home) = home else {
            return;
        };
        let opened = self.open_side(home, Some(session.clone()), kind);
        if let (SideKind::Notebook, Some(opened)) = (kind, opened) {
            self.auto_notebooks.insert(opened, Instant::now());
        }
        self.state.side_opened.insert(session.clone());
    }

    /// Invariant: a side pane the user closes stays closed, however it was opened: the session
    /// counts as shown, so the auto-open never splits one beside it again.
    pub(super) fn note_closed_side(&mut self) {
        let bound = self
            .state
            .focused_pane()
            .and_then(|pane| side_session(&pane.content))
            .cloned();
        if let Some(session) = bound {
            self.state.side_opened.insert(session);
        }
    }

    pub(super) fn close_idle_notebooks(&mut self, now: Instant) {
        let focused = self.state.focused_pane_id();
        let due: Vec<PaneId> = self
            .auto_notebooks
            .iter()
            .filter(|(_, seen)| now.saturating_duration_since(**seen) >= NOTEBOOK_IDLE)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            let session = match self.state.panes.get(&id).map(|pane| &pane.content) {
                Some(PaneContent::Notebook { session, .. }) => {
                    let running = session.as_ref().is_some_and(|session| {
                        crate::panes::notebook_cells(&self.state.notebooks, session)
                            .iter()
                            .any(|cell| cell.running)
                    });
                    if running {
                        continue;
                    }
                    session.clone()
                }
                _ => None,
            };
            self.auto_notebooks.remove(&id);
            if Some(id) == focused {
                continue;
            }
            let on_tab = self
                .state
                .tab()
                .is_some_and(|tab| tab.layout.pane_ids().contains(&id));
            if !on_tab {
                continue;
            }
            if let Some(tab) = self.state.tab_mut() {
                tab.layout.focus_pane(id);
            }
            self.state.close_focused_pane();
            if let Some(session) = session {
                self.state.side_opened.remove(&session);
            }
            self.dirty = true;
        }
    }

    pub(super) fn open_side(
        &mut self,
        home: PaneId,
        session: Option<SessionId>,
        kind: SideKind,
    ) -> Option<PaneId> {
        if let (SideKind::Diff, Some(session)) = (kind, &session) {
            self.refresh_branch(session);
        }
        if let Some(tab) = self.state.tab_mut() {
            tab.layout.focus_pane(home);
        }
        let side = if kind == SideKind::Notebook {
            NOTEBOOK_SHARE
        } else {
            0.5
        };
        self.split_share(Direction::Horizontal, 1.0 - side);
        let opened = self.state.focused_pane_id().filter(|id| *id != home);
        if let Some(pane) = self.state.focused_pane_mut() {
            (pane.content, pane.scroll_from_bottom) = match (kind, session) {
                (SideKind::Diff, Some(session)) => {
                    let scope = crate::model::ReviewScope::default();
                    let drawn = None;
                    (
                        PaneContent::SessionDiff {
                            session,
                            scope,
                            drawn,
                            ui: crate::panes::ReviewUi::default(),
                        },
                        crate::panes::TOP,
                    )
                }
                (_, session) => {
                    let (full, drawn) = (false, None);
                    (
                        PaneContent::Notebook {
                            session,
                            full,
                            drawn,
                        },
                        0,
                    )
                }
            };
        }
        if let Some(tab) = self.state.tab_mut() {
            tab.layout.focus_pane(home);
        }
        self.dirty = true;
        opened
    }

    pub(super) fn toggle_side(&mut self, outbound: &Outbound, kind: SideKind) {
        let Some(home) = self.state.focused_pane_id() else {
            return;
        };
        let on_side = self.state.panes.get(&home).is_some_and(|pane| match kind {
            SideKind::Notebook => matches!(pane.content, PaneContent::Notebook { .. }),
            SideKind::Diff => matches!(pane.content, PaneContent::SessionDiff { .. }),
        });
        if on_side {
            return self.apply_action(outbound, Action::ClosePane);
        }
        let session = match kind {
            SideKind::Notebook => self.state.focused_session(),
            SideKind::Diff => self.session_here(),
        };
        if kind == SideKind::Diff {
            // A review can commit: it is never another chat's because this pane has none.
            let Some(session) = &session else {
                return self.note(match self.on_editor() {
                    true => "no chat works in this file's folder",
                    false => "no session in this pane",
                });
            };
            let panes = self.state.tab().map(|tab| tab.layout.pane_ids());
            let open = panes.into_iter().flatten().find(|id| {
                let content = self.state.panes.get(id).map(|pane| &pane.content);
                matches!(content, Some(PaneContent::SessionDiff { session: of, .. }) if of == session)
            });
            if let Some(open) = open {
                return self.focus_pane(open);
            }
        }
        if let Some(side) = self.open_side(home, session, kind) {
            self.focus_pane(side);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NbCell;

    fn app_with_session() -> (App, SessionId) {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let session = SessionId("s-alpha".to_owned());
        let home = app.state.focused_pane_id().expect("a pane");
        if let Some(pane) = app.state.panes.get_mut(&home) {
            pane.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: None,
            };
        }
        (app, session)
    }

    /// The owner found the notebook's half-width default too wide: it opens at two fifths, so at
    /// a hundred columns it draws 41 wide where a plain split gives 51.
    #[test]
    fn a_new_notebook_takes_two_fifths_of_the_pane_area() {
        let (mut app, session) = app_with_session();
        app.maybe_open_side(&session, SideKind::Notebook);
        let area = ratatui::layout::Rect::new(0, 0, 100, 30);
        let widths: Vec<u16> = app
            .state
            .tab()
            .expect("a tab")
            .layout
            .panes(area)
            .iter()
            .map(|pane| pane.rect.width)
            .collect();
        assert_eq!(
            widths,
            [60, 41],
            "a fifth under the 51 a half split gives at 100 columns"
        );
    }

    /// Owner report: the notebook opened full-window, then shrank to the side panel. Every frame
    /// of its split draws it no wider than the 41 columns it settles at, growing toward them.
    #[test]
    fn a_new_notebook_grows_in_and_never_passes_its_width() -> Result<(), String> {
        let (mut app, session) = app_with_session();
        app.animate = true;
        app.clock = yi_tui::motion::Clock::Fixed(std::time::Instant::now());
        app.maybe_open_side(&session, SideKind::Notebook);
        let area = ratatui::layout::Rect::new(0, 0, 100, 30);
        let width = |app: &App| {
            let tab = app.state.tab()?;
            tab.layout.panes(area).last().map(|pane| pane.rect.width)
        };
        let mut last = 0;
        for frame in 0..=10 {
            if frame > 0 {
                app.clock.advance(super::super::SPLIT_ANIM / 8);
                app.tick_animations(app.clock.now());
            }
            let now = width(&app).ok_or("no notebook pane")?;
            assert!(now >= last && now <= 41, "frame {frame}: {now} columns");
            assert!(frame > 0 || now < 20, "the first frame is a sliver: {now}");
            last = now;
        }
        assert_eq!(last, 41, "settles at two fifths");
        assert!(app.animations.is_empty());
        Ok(())
    }

    #[test]
    fn the_review_side_keeps_the_half_split() {
        let (mut app, session) = app_with_session();
        let home = app.state.focused_pane_id().expect("home");
        app.open_side(home, Some(session), SideKind::Diff);
        let area = ratatui::layout::Rect::new(0, 0, 100, 30);
        let widths: Vec<u16> = app
            .state
            .tab()
            .expect("a tab")
            .layout
            .panes(area)
            .iter()
            .map(|pane| pane.rect.width)
            .collect();
        assert_eq!(widths, [50, 51], "Review opens at the generic half");
    }

    #[test]
    fn a_notebook_update_preserves_the_reader_but_a_full_replay_resets() {
        let (mut app, session) = app_with_session();
        app.maybe_open_side(&session, SideKind::Notebook);
        let opened = *app.auto_notebooks.keys().next().expect("auto-opened");
        let start = acp::ToolCallUpdate::new("c1")
            .title("ipython")
            .raw_input(json!({"code": "x = 1"}));
        app.fill_notebook(&session, &acp::SessionUpdate::ToolCallUpdate(start));
        app.state
            .panes
            .get_mut(&opened)
            .expect("notebook")
            .scroll_from_bottom = 7;
        let end = acp::ToolCallUpdate::new("c1")
            .title("ipython")
            .status(acp::ToolCallStatus::Completed)
            .raw_output(json!({"stdout": "1\n"}));
        app.fill_notebook(&session, &acp::SessionUpdate::ToolCallUpdate(end));
        assert_eq!(app.state.panes[&opened].scroll_from_bottom, 7);
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-notebook-scroll-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.absorb_history(&outbound, &session, &[], true);
        assert_eq!(app.state.panes[&opened].scroll_from_bottom, 0);
        outbound.shutdown();
    }

    #[test]
    fn an_idle_auto_notebook_closes_and_the_next_cell_reopens_it() {
        let (mut app, session) = app_with_session();
        let home = app.state.focused_pane_id().expect("home");
        app.maybe_open_side(&session, SideKind::Notebook);
        assert_eq!(app.state.panes.len(), 2, "opened beside the chat");
        let later = Instant::now() + NOTEBOOK_IDLE;
        app.state.notebooks.insert(
            session.clone(),
            vec![NbCell {
                running: true,
                ..NbCell::default()
            }],
        );
        app.close_idle_notebooks(later);
        assert_eq!(app.state.panes.len(), 2, "a running cell holds it open");
        app.state.notebooks.clear();
        app.close_idle_notebooks(later);
        assert_eq!(app.state.panes.len(), 1, "closed once idle");
        assert_eq!(app.state.focused_pane_id(), Some(home), "focus back home");
        assert!(app.auto_notebooks.is_empty());
        app.maybe_open_side(&session, SideKind::Notebook);
        assert_eq!(app.state.panes.len(), 2, "the next cell opens it again");
    }

    /// Incident: closing the notebook and reopening it showed "no kernel cells yet" while the
    /// kernel still held every variable; a cell that ran while it was closed was also lost.
    #[test]
    fn cells_survive_the_notebook_closing_and_reopening() {
        let (mut app, session) = app_with_session();
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-notebook-persist-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        let send = |app: &mut App, update: acp::ToolCallUpdate| {
            let update = acp::UpdateSessionNotification::new(
                session.0.clone(),
                acp::SessionUpdate::ToolCallUpdate(update),
            );
            app.reduce_update(&outbound, update);
        };
        let start = |id: &str, code: &str| {
            acp::ToolCallUpdate::new(id)
                .title("ipython")
                .raw_input(json!({"code": code}))
        };
        let end = |id: &str, stdout: &str| {
            acp::ToolCallUpdate::new(id)
                .status(acp::ToolCallStatus::Completed)
                .raw_output(json!({"stdout": stdout}))
        };
        send(&mut app, start("c1", "x = 1 + 2"));
        send(&mut app, end("c1", "3\n"));
        let opened = *app.auto_notebooks.keys().next().expect("auto-opened");
        if let Some(tab) = app.state.tab_mut() {
            tab.layout.focus_pane(opened);
        }
        app.state.close_focused_pane();
        assert_eq!(app.state.panes.len(), 1, "closed");
        send(&mut app, start("c2", "x * 2"));
        send(&mut app, end("c2", "6\n"));
        outbound.shutdown();
        app.state.side_opened.clear();
        app.maybe_open_side(&session, SideKind::Notebook);
        assert_eq!(app.state.panes.len(), 2, "reopened");
        let cells = &app.state.notebooks[&session];
        let seen: Vec<_> = cells
            .iter()
            .map(|c| (c.code.as_str(), c.stdout.as_str()))
            .collect();
        assert_eq!(seen, [("x = 1 + 2", "3\n"), ("x * 2", "6\n")]);
    }

    /// Incident: re-pointing a notebook pane to another session kept the rows cached for the
    /// first, so the title named the new session over the old one's cells.
    #[test]
    fn a_repointed_notebook_pane_shows_the_new_sessions_cells() {
        let (mut app, alpha) = app_with_session();
        let beta = SessionId("s-beta".to_owned());
        let pane = app.state.focused_pane_id().expect("pane");
        let cell = |code: &str| {
            vec![NbCell {
                number: 1,
                code: code.to_owned(),
                ..NbCell::default()
            }]
        };
        app.state
            .notebooks
            .insert(alpha.clone(), cell("alpha_marker"));
        app.state
            .notebooks
            .insert(beta.clone(), cell("beta_marker"));
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = PaneContent::Notebook {
                session: Some(alpha),
                full: false,
                drawn: None,
            };
        }
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let area = ratatui::layout::Rect::new(0, 0, 100, 30);
        let shown = |app: &mut App| -> String {
            let view = crate::render::compute_view(app, area, &theme);
            view.panes
                .iter()
                .flat_map(|pane| &pane.lines)
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(shown(&mut app).contains("alpha_marker"));
        app.bind_pane(pane, &beta);
        let after = shown(&mut app);
        assert!(after.contains("beta_marker"), "{after}");
        assert!(!after.contains("alpha_marker"), "{after}");
    }

    #[test]
    fn a_focused_auto_notebook_becomes_the_users() {
        let (mut app, session) = app_with_session();
        app.maybe_open_side(&session, SideKind::Notebook);
        let opened = *app.auto_notebooks.keys().next().expect("tracked");
        if let Some(tab) = app.state.tab_mut() {
            tab.layout.focus_pane(opened);
        }
        app.close_idle_notebooks(Instant::now() + NOTEBOOK_IDLE);
        assert_eq!(app.state.panes.len(), 2, "stays open");
        assert!(app.auto_notebooks.is_empty(), "no longer tracked");
    }

    #[test]
    fn a_notebook_the_user_opened_and_closed_stays_closed() {
        let (mut app, session) = app_with_session();
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-notebook-manual-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.toggle_side(&outbound, SideKind::Notebook);
        assert_eq!(app.state.panes.len(), 2, "the user opened it");
        app.apply_action(&outbound, crate::keys::Action::ClosePane);
        assert_eq!(app.state.panes.len(), 1, "the user closed it");
        let start = acp::ToolCallUpdate::new("c1")
            .title("ipython")
            .raw_input(json!({"code": "x = 1"}));
        app.absorb_kernel(&session, &acp::SessionUpdate::ToolCallUpdate(start));
        outbound.shutdown();
        assert_eq!(app.state.panes.len(), 1, "reopened behind the user's back");
    }

    #[test]
    fn a_review_the_user_opened_and_closed_stays_closed() {
        let (mut app, session) = app_with_session();
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-review-manual-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.toggle_side(&outbound, SideKind::Diff);
        assert_eq!(app.state.panes.len(), 2, "the user opened it");
        app.apply_action(&outbound, crate::keys::Action::ClosePane);
        assert_eq!(app.state.panes.len(), 1, "the user closed it");
        let edit = acp::ToolCallUpdate::new("e1").raw_output(json!({
            "patch": "diff --git a/tide.rs b/tide.rs\n+++ b/tide.rs\n@@ -1 +1 @@\n-a\n+b\n",
            "added": 1,
            "removed": 1,
        }));
        let edit = acp::SessionUpdate::ToolCallUpdate(edit);
        app.absorb_edit(&outbound, &session, &edit);
        app.absorb_tracked(
            &session,
            &["tide.rs".to_owned()],
            &json!({"tracked": [true]}),
            true,
        );
        outbound.shutdown();
        assert_eq!(app.state.panes.len(), 1, "reopened behind the user's back");
    }

    /// Dies with the review of another chat of the tab in front, whose work a commit from there
    /// would take, with a second one opened, with a file nobody's chat works on given to one, or
    /// with a lane's file given to the chat of the repository around it, or one of the chat on
    /// screen to an old chat that is only listed.
    #[test]
    fn the_review_key_opens_the_review_of_the_pane_it_is_pressed_in() {
        let (mut app, alpha) = app_with_session();
        let (outbound, _) = Outbound::capture();
        let a = app.state.focused_pane_id().expect("a pane");
        let beta = SessionId("s-beta".to_owned());
        let old = SessionId("s-old".to_owned());
        let open = |app: &mut App, content| {
            app.state.split_focused(Direction::Horizontal);
            app.state.focused_pane_mut().expect("a pane").content = content;
            app.state.focused_pane_id().expect("a pane")
        };
        let chat = PaneContent::Session {
            session: Some(beta.clone()),
            chat: None,
        };
        let b = open(&mut app, chat);
        for (id, root) in [
            (&alpha, "/repo é"),
            (&beta, "/repo é/lanes/b"),
            (&old, "/repo é/docs"),
        ] {
            app.state.upsert_row(crate::model::SessionRow {
                id: id.clone(),
                root: root.to_owned(),
                status: crate::model::SessionStatus::Idle,
                attached: true,
                name: None,
                created_ms: 0,
                last_ms: 0,
                pinned: None,
            });
        }
        let file = |app: &mut App, path: &str| {
            let editor = crate::model::Editor::new(path, "x\n", "/repo é".to_owned());
            let tabs = crate::editor_view::Tabs::new(editor);
            open(app, PaneContent::Editor(Box::new(tabs)))
        };
        let mine = file(&mut app, "/repo é/lanes/b/é.rs");
        let docs = file(&mut app, "/repo é/docs/é.rs");
        let nobodys = file(&mut app, "/else/é.rs");
        let press = |app: &mut App, pane| {
            app.focus_pane(pane);
            app.toggle_side(&outbound, SideKind::Diff);
            let shown = app.state.focused_pane().map(|pane| &pane.content);
            let of = match shown {
                Some(PaneContent::SessionDiff { session, .. }) => Some(session.clone()),
                _ => None,
            };
            (of, app.state.panes.len())
        };
        assert_eq!(press(&mut app, nobodys), (None, 5));
        let said = app.state.banner.clone();
        assert_eq!(said.as_deref(), Some("no chat works in this file's folder"));
        for (pane, of, panes) in [
            (a, &alpha, 6),
            (b, &beta, 7),
            (docs, &alpha, 7),
            (mine, &beta, 7),
        ] {
            assert_eq!(press(&mut app, pane), (Some(of.clone()), panes));
        }
        let inside = app.state.focused_pane_id().expect("the review");
        assert_eq!(
            press(&mut app, inside).1,
            6,
            "the key closes it from inside"
        );
    }

    /// Dies with a save held up by the old chats of a folder below, which the host all refuses,
    /// while the chat of the repository around it is only listed too.
    #[test]
    fn a_refused_chat_gives_way_to_one_of_another_folder() {
        let (mut app, _) = app_with_session();
        for (id, root) in [
            ("s-old1", "/repo é/docs"),
            ("s-old2", "/repo é/docs"),
            ("s-old3", "/repo é/docs"),
            ("s-good", "/repo é"),
        ] {
            app.state.upsert_row(crate::model::SessionRow {
                id: SessionId(id.to_owned()),
                root: root.to_owned(),
                status: crate::model::SessionStatus::Idle,
                attached: true,
                name: None,
                created_ms: 0,
                last_ms: 0,
                pinned: None,
            });
        }
        let asks_of = |app: &App, tried: &[SessionId]| {
            let asked = app.draft_session("/repo é/docs/é.rs", tried, None);
            asked.expect("a chat")
        };
        let first = asks_of(&app, &[]);
        assert!(first.0.starts_with("s-old"), "{first:?}");
        let next = asks_of(&app, std::slice::from_ref(&first));
        assert_eq!(next.0, "s-good");
        let last = asks_of(&app, &[first.clone(), next]);
        assert!(last.0.starts_with("s-old") && last != first, "{last:?}");

        // Two chats of one folder on screen: a refusal by one goes to the other, not to an old one.
        for id in [&first, &last] {
            app.state.split_focused(Direction::Horizontal);
            app.state.focused_pane_mut().expect("a pane").content = PaneContent::Session {
                session: Some(id.clone()),
                chat: None,
            };
        }
        let shown = asks_of(&app, &[]);
        assert_eq!(shown, last, "the focused one");
        assert_eq!(asks_of(&app, &[shown]), first);
    }
}
