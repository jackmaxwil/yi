use ratatui::crossterm::event::{KeyCode, KeyEvent};

use serde_json::{Value, json};
use yi_types::acp::{AcpForkParams, AcpForkPosition};
use yi_types::entry::Entry;
use yi_types::message::AgentMessage;

use crate::client::Outbound;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::menu::{Facts, Menu, Target, Verb};
use crate::model::{Mode, PaneContent, SessionId, SessionRow, SessionStatus, Zone, now_ms};
use ratatui::layout::Direction;

use super::port::PortRequest;
use super::{App, MouseKind, RequestKind};

const UNWRAPPED: usize = 10_000;

impl App {
    fn target_at(&self, x: u16, y: u16) -> Option<Target> {
        let hits = self.hits.as_ref()?;
        if x < hits.sidebar_width {
            let (_, index) = hits.sidebar_rows.iter().find(|(row, _)| *row == y)?;
            return Some(Target::Session(*index));
        }
        let pane = &hits.pane_at(x, y)?;
        let message = match &self.state.panes.get(pane)?.content {
            PaneContent::Session {
                chat: Some(chat), ..
            } => chat.app.pane_row(y).flatten().and_then(|(cell, _)| {
                let (said, source) = chat.app.said(cell)?;
                let entry = chat.app.locate(cell, &chat.port.drawn()).cloned();
                Some((said, source.to_owned(), entry.map(Box::new)))
            }),
            _ => None,
        };
        Some(match message {
            Some((said, source, entry)) => Target::Message {
                pane: *pane,
                source,
                said,
                entry,
            },
            None => Target::Pane(*pane),
        })
    }

    fn open_menu(&mut self, target: Target, at: (u16, u16)) {
        let running = match &target {
            Target::Message { pane, .. } => self.state.panes.get(pane).is_some_and(|pane| {
                matches!(&pane.content, PaneContent::Session { chat: Some(chat), .. } if chat.app.is_running())
            }),
            Target::Pane(_) | Target::Session(_) | Target::NewSession(_) => false,
        };
        let pinned = match &target {
            Target::Session(index) => self
                .state
                .order
                .get(*index)
                .and_then(|id| self.state.sessions.get(id))
                .is_some_and(|row| row.pinned.is_some()),
            Target::Message { .. } | Target::Pane(_) | Target::NewSession(_) => false,
        };
        let tabs = match &target {
            Target::Pane(pane) => self.tabs_of(*pane),
            _ => None,
        };
        let file = tabs.is_some();
        let (code, owned) = tabs.map_or((false, false), |tabs| {
            (tabs.code.offers(), tabs.draft.session.is_some())
        });
        let review = matches!(&target, Target::Pane(id) if self.state.panes.get(id)
            .is_some_and(|pane| matches!(pane.content, PaneContent::SessionDiff { .. })));
        let tab = self.state.tab();
        let facts = Facts {
            cmd: self.cmd_hints,
            running,
            open: self.state.open_apps.clone(),
            file,
            owned,
            last_pane: tab.is_none_or(|tab| tab.layout.pane_ids().len() < 2),
            zoomed: tab.is_some_and(|tab| tab.zoomed),
            pinned,
            code,
            review,
        };
        self.state.mode = Mode::Menu(Menu::new(target, at, &facts));
        self.dirty = true;
    }

    /// With one project a new session starts there; with several every entry asks which.
    pub(super) fn new_session(&mut self, outbound: &Outbound, at: (u16, u16)) {
        let roots = crate::sidebar::project_roots(&self.state);
        match (roots.len(), self.state.focused_pane_id()) {
            (0 | 1, Some(pane)) => {
                let root = roots
                    .first()
                    .cloned()
                    .unwrap_or_else(|| self.state.root.clone());
                self.new_session_into(outbound, pane, root);
            }
            _ => self.open_menu(Target::NewSession(roots), at),
        }
    }

    /// A new pane or tab opens a chat in the project of the pane it came from.
    pub(super) fn open_chat_beside(&mut self, outbound: &Outbound, direction: Option<Direction>) {
        let root = (self.state.focused_pane_id())
            .and_then(|id| self.state.panes.get(&id)?.session().cloned())
            .map_or_else(|| self.state.root.clone(), |session| self.root_of(&session));
        match direction {
            Some(direction) => self.split_share(direction, 0.5),
            None => self.state.new_tab(),
        }
        if let Some(pane) = self.state.focused_pane_id() {
            self.new_session_into(outbound, pane, root);
        }
    }

    pub(super) fn right_click(&mut self, x: u16, y: u16) {
        if let Some(target) = self.target_at(x, y) {
            if let Target::Pane(pane) = &target {
                self.code_point(*pane, x, y);
            }
            self.open_menu(target, (x, y));
        }
    }

    pub(super) fn open_menu_for_focus(&mut self) {
        let Some(hits) = &self.hits else { return };
        let opened = match self.state.zone {
            Zone::Sidebar if self.state.header.is_some() => None,
            Zone::Sidebar => hits
                .sidebar_rows
                .iter()
                .find(|(_, index)| *index == self.state.selected)
                .map(|(row, index)| (Target::Session(*index), (1, *row))),
            Zone::Panes => self.state.focused_pane_id().and_then(|id| {
                let rect = hits.rect_of(id)?;
                let at = (rect.x.saturating_add(2), rect.y.saturating_add(1));
                Some((Target::Pane(id), at))
            }),
        };
        if let Some((target, at)) = opened {
            self.open_menu(target, at);
        }
    }

    pub(super) fn pin_focus(&mut self, outbound: &Outbound) {
        let target = match self.state.zone {
            Zone::Sidebar if self.state.header.is_some() => None,
            Zone::Sidebar => self.state.selected_id().cloned(),
            Zone::Panes => self.state.focused_session(),
        };
        match target {
            Some(id) => self.toggle_pin(outbound, &id),
            None => self.note("no session to pin"),
        }
    }

    /// Invariant: a row shows a pin only once the daemon answers it, so a refused pin never does.
    pub(super) fn toggle_pin(&mut self, outbound: &Outbound, id: &SessionId) {
        let Some(row) = self.state.sessions.get(id) else {
            return self.note("no session to pin");
        };
        let params = json!({"sessionId": id.0, "pinned": row.pinned.is_none(), "cwd": row.root});
        self.send_request(outbound, RequestKind::Pin(id.clone()), "_yi/pin", params);
    }

    pub(super) fn absorb_pin(&mut self, id: &SessionId, result: &Value) {
        if let Some(row) = self.state.sessions.get_mut(id) {
            row.pinned = result.get("pinnedMs").and_then(Value::as_u64);
        }
    }

    fn close_menu(&mut self) {
        self.state.mode = Mode::Normal;
        self.dirty = true;
    }

    pub(super) fn menu_key(&mut self, outbound: &Outbound, key: KeyEvent) {
        let Mode::Menu(menu) = &mut self.state.mode else {
            return;
        };
        self.dirty = true;
        if let Some(hits) = &self.hits {
            menu.keep(&hits.overlays);
        }
        match key.code {
            KeyCode::Up => menu.step(false),
            KeyCode::Down => menu.step(true),
            KeyCode::Right => {
                menu.descend();
            }
            KeyCode::Left | KeyCode::Esc if menu.levels.len() > 1 => {
                menu.levels.pop();
            }
            KeyCode::Left | KeyCode::Esc => self.close_menu(),
            KeyCode::Enter | KeyCode::Char(' ') => self.activate(outbound),
            _ => {}
        }
    }

    /// A press inside the menu picks the row under it; outside, it closes the menu, and a
    /// right press there opens the next one where it landed.
    pub(super) fn menu_mouse(&mut self, outbound: &Outbound, kind: MouseKind, x: u16, y: u16) {
        let Mode::Menu(menu) = &mut self.state.mode else {
            return;
        };
        let rects = self
            .hits
            .as_ref()
            .map(|hits| hits.overlays.clone())
            .unwrap_or_default();
        let hit = crate::menu::hit(menu, &rects, x, y);
        match (kind, hit) {
            (MouseKind::Moved, Some((depth, Some(row)))) => {
                if menu.point(depth, row) {
                    menu.descend();
                    self.dirty = true;
                }
            }
            (MouseKind::Down | MouseKind::RightDown, Some((depth, Some(row)))) => {
                menu.point(depth, row);
                self.activate(outbound);
            }
            (MouseKind::Down, None) => self.close_menu(),
            (MouseKind::RightDown, None) => {
                self.close_menu();
                self.right_click(x, y);
            }
            _ => {}
        }
    }

    fn activate(&mut self, outbound: &Outbound) {
        let Mode::Menu(menu) = &mut self.state.mode else {
            return;
        };
        if menu.descend() {
            self.dirty = true;
            return;
        }
        let Some(item) = menu.current() else { return };
        if let Some(reason) = item.blocked {
            return self.note(reason);
        }
        let Some(verb) = item.verb else { return };
        let Mode::Menu(menu) = std::mem::replace(&mut self.state.mode, Mode::Normal) else {
            return;
        };
        self.dirty = true;
        self.run_verb(outbound, menu.target, verb);
    }

    pub(super) fn focus_pane(&mut self, pane: PaneId) {
        if let Some(tab) = self.state.tab_mut() {
            tab.layout.focus_pane(pane);
        }
        self.state.focus_panes();
    }

    fn run_verb(&mut self, outbound: &Outbound, target: Target, verb: Verb) {
        let pane = match &target {
            Target::Message { pane, .. } | Target::Pane(pane) => Some(*pane),
            Target::Session(_) | Target::NewSession(_) => None,
        };
        let here = |pane| {
            self.state
                .tab()
                .is_some_and(|tab| tab.layout.pane_ids().contains(&pane))
        };
        // Incident: an idle notebook closed itself under an open menu, and Close then closed the
        // chat that had focus; a verb whose pane is gone does nothing.
        if pane.is_some_and(|pane| !here(pane)) {
            return self.note("that pane has closed");
        }
        match (target, verb) {
            (Target::Message { source, .. }, Verb::Copy) => self.copy_out(&source),
            (Target::Message { source, .. }, Verb::CopyPlain) => {
                let rows: Vec<String> = yi_tui::markdown::render(&source, UNWRAPPED, &self.theme)
                    .iter()
                    .map(|line| {
                        line.spans
                            .iter()
                            .map(|span| span.content.as_ref())
                            .collect()
                    })
                    .collect();
                self.copy_out(&crate::select::words(&rows));
            }
            (
                Target::Message {
                    pane,
                    entry: Some(entry),
                    ..
                },
                verb @ (Verb::CopyJson | Verb::Inspect | Verb::Rewind { .. } | Verb::Fork { .. }),
            ) => {
                self.ledger_verb(outbound, pane, &entry, verb);
            }
            (Target::Message { source, .. }, Verb::OpenWith(at)) => {
                let Some(name) = self.state.open_apps.get(at).cloned() else {
                    return;
                };
                self.open_with(outbound, name, source);
            }
            (Target::Message { pane, source, .. }, Verb::Quote) => {
                self.focus_pane(pane);
                if let Some(chat) = self.focused_chat() {
                    chat.app.quote(&source);
                }
            }
            (Target::Pane(pane), Verb::CopyPath) => {
                self.focus_pane(pane);
                if let Some(path) = self.editor_mut().map(|editor| editor.path.clone()) {
                    self.copy_out(&path);
                }
            }
            (Target::Pane(pane), Verb::Act(action)) => {
                self.focus_pane(pane);
                self.apply_action(outbound, action);
            }
            (Target::NewSession(roots), Verb::NewIn(at)) => {
                let root = roots.get(at).cloned();
                if let (Some(root), Some(pane)) = (root, self.state.focused_pane_id()) {
                    self.new_session_into(outbound, pane, root);
                }
            }
            (Target::NewSession(_), Verb::Act(action)) => self.apply_action(outbound, action),
            (Target::Session(index), Verb::Open) => {
                self.state.selected = index;
                self.state.cursor_moved = true;
                self.open_selected(outbound);
            }
            (Target::Session(_), Verb::OpenBeside) if !self.connected() => {
                self.note("not connected")
            }
            (Target::Session(index), Verb::Pin) => {
                if let Some(id) = self.state.order.get(index).cloned() {
                    self.toggle_pin(outbound, &id);
                }
            }
            (Target::Session(index), Verb::Attach) => {
                if let Some(id) = self.state.order.get(index).cloned() {
                    self.attach_chat(&id);
                }
            }
            (Target::Session(index), Verb::OpenBeside) => {
                self.state.selected = index;
                self.state.cursor_moved = true;
                self.apply_action(outbound, Action::SplitRight);
                self.open_selected(outbound);
            }
            _ => {}
        }
    }
}

impl App {
    fn ledger_verb(&mut self, outbound: &Outbound, pane: PaneId, entry: &Entry, verb: Verb) {
        let session = self
            .state
            .panes
            .get(&pane)
            .and_then(|pane| pane.session().cloned());
        let id = entry.id().to_owned();
        match (verb, session) {
            (Verb::CopyJson, _) => {
                let json = serde_json::to_string_pretty(entry).unwrap_or_default();
                self.copy_out(&json);
            }
            (Verb::Inspect, _) => self.read_beside(pane, format!("entry {id}"), inspect(entry)),
            (Verb::Rewind { .. }, _) if self.pane_running(pane) => {
                self.note("wait for the turn to end");
            }
            (Verb::Rewind { files }, Some(session)) => {
                let request = if files {
                    PortRequest::RewindFiles(id)
                } else {
                    PortRequest::Rewind(id)
                };
                self.send_port_request(outbound, pane, &session, request);
            }
            (Verb::Fork { at }, Some(session)) => {
                let Some(new) = self.beside(
                    pane,
                    PaneContent::Session {
                        session: None,
                        chat: None,
                    },
                ) else {
                    return;
                };
                let position = if at {
                    AcpForkPosition::At
                } else {
                    AcpForkPosition::Before
                };
                let asked = AcpForkParams {
                    session_id: session.0,
                    entry_id: id,
                    position,
                };
                let params = serde_json::to_value(asked).unwrap_or_default();
                self.send_request(outbound, RequestKind::Fork(new), "_yi/fork", params);
            }
            _ => self.note("this pane has no session"),
        }
    }

    /// Invariant: a rewind re-attaches the history a running turn is writing, and a turn can
    /// start while the menu is open, so the menu's own reading is checked again here.
    fn pane_running(&self, pane: PaneId) -> bool {
        self.state.panes.get(&pane).is_some_and(|pane| {
            matches!(&pane.content, PaneContent::Session { chat: Some(chat), .. } if chat.app.is_running())
        })
    }

    fn read_beside(&mut self, pane: PaneId, path: String, source: String) {
        let workdir = self.session_dir();
        let content = PaneContent::Markdown {
            path,
            source,
            workdir,
            drawn: None,
        };
        let opened = self.beside(pane, content);
        if let Some(opened) = opened.and_then(|id| self.state.panes.get_mut(&id)) {
            opened.scroll_from_bottom = crate::panes::TOP;
        }
    }

    /// A pane opened to the right of `pane` and focused; `None` when the split made none.
    fn beside(&mut self, pane: PaneId, content: PaneContent) -> Option<PaneId> {
        self.focus_pane(pane);
        self.split_share(ratatui::layout::Direction::Horizontal, 0.5);
        let new = self.state.focused_pane_id().filter(|id| *id != pane)?;
        if let Some(slot) = self.state.panes.get_mut(&new) {
            slot.content = content;
        }
        Some(new)
    }

    /// The fork's session opens in the pane made for it; a re-ask puts the prompt back to edit.
    pub(super) fn absorb_fork(&mut self, outbound: &Outbound, pane: PaneId, reply: &Value) {
        // Invariant: the pane was made empty for this fork; one the person has since bound to
        // another session keeps it.
        let empty = matches!(
            self.state.panes.get(&pane).map(|pane| &pane.content),
            Some(PaneContent::Session {
                session: None,
                chat: None
            })
        );
        let id = reply.pointer("/result/sessionId").and_then(Value::as_str);
        let Some(id) = id.filter(|_| empty) else {
            if empty {
                self.focus_pane(pane);
                self.apply_action(outbound, Action::ClosePane);
            }
            let why = reply.pointer("/error/message").and_then(Value::as_str);
            return self.note(&format!("fork: {}", why.unwrap_or("its pane was reused")));
        };
        let session = SessionId(id.to_owned());
        self.state.upsert_row(SessionRow {
            id: session.clone(),
            root: self.state.root.clone(),
            status: SessionStatus::Idle,
            attached: true,
            name: None,
            created_ms: now_ms(),
            last_ms: 0,
            pinned: None,
        });
        self.resume_into(outbound, pane, &session);
        // Incident: a daemon from the last build keeps serving after a rebuild, and its worker
        // still puts the prompt at the result's root.
        let prefill = reply
            .pointer("/result/_meta/yi/prefill")
            .or_else(|| reply.pointer("/result/prefill"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(PaneContent::Session {
            chat: Some(chat), ..
        }) = self
            .state
            .panes
            .get_mut(&pane)
            .map(|pane| &mut pane.content)
            && !prefill.is_empty()
        {
            chat.app.set_draft_if_empty(prefill);
        }
    }
}

/// The entry with what its message cost on top; a duration is the gap to the entry before it,
/// which the ledger does not store, so the pane says it is derived.
fn inspect(entry: &Entry) -> String {
    let mut shown = serde_json::to_value(entry).unwrap_or_default();
    elide_images(&mut shown);
    let json = serde_json::to_string_pretty(&shown).unwrap_or_default();
    let mut head = format!("**entry** `{}`", entry.id());
    if let Entry::Message {
        message:
            AgentMessage::Assistant {
                usage,
                provider,
                model,
                stop_reason,
                ..
            },
        ..
    } = entry
    {
        head.push_str(&format!(
            "\n\n**model** {provider}/{model} · **stop** {stop_reason:?}\n\n"
        ));
        if usage.unknown {
            head.push_str("**usage** not reported");
        } else {
            head.push_str(&format!(
                "**tokens** in {} · out {} · cache read {} · cache write {} · **cost** ${}",
                usage.input, usage.output, usage.cache_read, usage.cache_write, usage.cost.total
            ));
        }
    }
    format!("{head}\n\n```json\n{json}\n```\n")
}

/// An image block's base64 becomes its size: a pasted screenshot is megabytes the pane would
/// highlight on every frame. Raw JSON still copies the whole entry.
fn elide_images(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let image = fields.get("type").and_then(Value::as_str) == Some("image");
            for (key, field) in fields.iter_mut() {
                match (image, key.as_str(), &field) {
                    (true, "data", Value::String(data)) => {
                        *field = Value::String(format!("[…] {} bytes of base64", data.len()));
                    }
                    _ => elide_images(field),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(elide_images),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_tui::colors::{ColorTier, Theme};
    fn register_other_session(app: &mut App) -> SessionId {
        let id = SessionId("other".to_owned());
        app.state.upsert_row(SessionRow {
            id: id.clone(),
            root: "/other".to_owned(),
            status: SessionStatus::Idle,
            attached: false,
            name: Some("other".to_owned()),
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        });
        id
    }

    #[test]
    fn a_verb_whose_pane_closed_under_the_menu_does_nothing() -> Result<(), String> {
        let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-menu-stale-pane-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.apply_action(&outbound, Action::SplitRight);
        let open = |app: &App| app.state.tab().map_or(0, |tab| tab.layout.pane_ids().len());
        let mut ids = crate::layout::PaneIds::default();
        let gone = std::iter::repeat_with(|| ids.allocate())
            .take(64)
            .find(|id| {
                app.state
                    .tab()
                    .is_some_and(|tab| !tab.layout.pane_ids().contains(id))
            })
            .ok_or("no free pane id")?;
        let facts = Facts {
            cmd: false,
            running: false,
            open: Vec::new(),
            last_pane: false,
            file: false,
            owned: false,
            zoomed: false,
            pinned: false,
            code: false,
            review: false,
        };
        app.state.mode = Mode::Menu(Menu::new(Target::Pane(gone), (0, 0), &facts));
        app.activate(&outbound);
        outbound.shutdown();
        assert_eq!(open(&app), 2, "Close reached the pane that had focus");
        Ok(())
    }

    #[test]
    fn every_new_session_entry_asks_and_the_choice_sets_the_root() -> Result<(), String> {
        let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
        app.state.link = crate::model::Link::Connected;
        register_other_session(&mut app);
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-menu-new-session-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        app.new_session(&outbound, (0, 0));
        let Mode::Menu(menu) = &app.state.mode else {
            return Err("the new-session action did not open the project chooser".to_owned());
        };
        let Target::NewSession(roots) = &menu.target else {
            return Err("the chooser has the wrong target".to_owned());
        };
        let roots = roots.clone();
        assert_eq!(roots, ["/repo", "/other"]);
        app.run_verb(&outbound, Target::NewSession(roots.clone()), Verb::NewIn(1));
        let started = app
            .pending
            .values()
            .find_map(|pending| match &pending.kind {
                RequestKind::NewSession(_, root) => Some(root.as_str()),
                _ => None,
            });
        outbound.shutdown();
        assert_eq!(started, roots.get(1).map(String::as_str));
        Ok(())
    }

    /// A split or a new tab opened an empty pane with no chat, so the person had to start one
    /// by hand in every pane they opened.
    #[test]
    fn a_new_pane_or_tab_opens_chat() -> Result<(), String> {
        let mut app = App::new("/repo".to_owned(), Theme::new(ColorTier::TrueColor, true));
        app.state.link = crate::model::Link::Connected;
        let other = register_other_session(&mut app);
        let (events, _received) = crate::client::events();
        let socket = std::env::temp_dir().join("yi-menu-new-pane-chat-no-daemon.sock");
        let (outbound, _threads) = crate::client::spawn(socket, events);
        let first = app.state.focused_pane_id().ok_or("no focused pane")?;
        app.bind_pane(first, &other);
        let mut opened = Vec::new();
        for action in [Action::SplitRight, Action::SplitDown, Action::NewTab] {
            app.apply_action(&outbound, action);
            let pane = app.state.focused_pane_id().ok_or("no focused pane")?;
            app.bind_pane(pane, &other);
            opened.push(pane);
        }
        let started: Vec<_> = (app.pending.values())
            .filter_map(|pending| match &pending.kind {
                RequestKind::NewSession(pane, root) => Some((*pane, root.clone())),
                _ => None,
            })
            .collect();
        outbound.shutdown();
        for pane in opened {
            assert!(
                started.contains(&(pane, "/other".to_owned())),
                "{pane:?} did not open in the focused pane's project /other: {started:?}"
            );
        }
        Ok(())
    }

    /// A pasted screenshot is megabytes of base64 the pane would highlight every frame; Inspect
    /// shows its size and keeps every other field.
    #[test]
    fn inspect_shows_an_image_by_its_size() {
        let mut entry = serde_json::json!({"message": {"content": [
            {"type": "image", "data": "aGVsbG8=", "mimeType": "image/png"},
            {"type": "text", "text": "see"}]}});
        elide_images(&mut entry);
        let blocks = &entry["message"]["content"];
        assert_eq!(blocks[0]["data"], "[…] 8 bytes of base64");
        assert_eq!(blocks[0]["mimeType"], "image/png");
        assert_eq!(blocks[1]["text"], "see");
    }
}
