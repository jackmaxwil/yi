//! The debugger over the wire: whose is asked and when, what the answers and notices reach, and
//! the keys and presses of its pane and of a file's line numbers.

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Direction;
use serde_json::Value;
use yi_types::debug::{
    AcpDebugChanged, Breakpoint, DEBUG_METHOD, DebugAsk, DebugField, DebugFrame, DebugHeld,
    DebugParams, DebugStatus, UNDER_CLASHES, UNDER_TIMELINE, UNSURE, toggled,
};
use yi_types::search::{BUSY, RESTARTING};

use super::{App, Outbound, RequestKind};
use crate::debugger::{At, Debugger, Press, chord, control, function_key};
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{Editor, PaneContent, SessionId};

impl App {
    fn ask_debug(&mut self, outbound: &Outbound, session: &SessionId, ask: DebugAsk) {
        let look = ask == DebugAsk::Look;
        let held = self.debugs.entry(session.clone()).or_default();
        if let (true, Some(why)) = (held.older && !look, held.refused.clone()) {
            return self.note(&why);
        }
        let params = DebugParams {
            session_id: session.0.clone(),
            ask,
        };
        let params = serde_json::to_value(params).unwrap_or_default();
        let kind = RequestKind::Debug(session.clone(), look);
        self.send_request(outbound, kind, DEBUG_METHOD, params);
    }

    /// The link is gone, and what a person asked with it: that is said, and how each debugger
    /// stands is asked again.
    pub(super) fn lose_debug(&mut self) {
        let lost = (self.pending)
            .extract_if(|_, pending| matches!(pending.kind, RequestKind::Debug(_, false)));
        for (_, pending) in lost {
            if let RequestKind::Debug(session, look) = pending.kind {
                let held = self.debugs.entry(session).or_default();
                held.refuse(look, UNSURE.to_owned());
            }
        }
        self.look_debug(None);
    }

    /// Asks again how a session's debugger stands, or each one's: its worker was replaced, or the
    /// link came back.
    pub(super) fn look_debug(&mut self, session: Option<&SessionId>) {
        for (id, held) in &mut self.debugs {
            if session.is_none_or(|session| session == id) {
                held.forget();
            }
        }
    }

    /// Each session whose debugger a pane or a file's line numbers show is asked how it stands,
    /// and again a while later when no answer came.
    pub(super) fn pump_debug(&mut self, outbound: &Outbound, now: std::time::Duration) {
        if !self.connected() {
            return;
        }
        let mut shown: Vec<SessionId> = Vec::new();
        for pane in self.state.panes.values() {
            match &pane.content {
                PaneContent::Debugger(pane) => shown.push(pane.session.clone()),
                PaneContent::Editor(tabs) => shown.extend(tabs.draft.session.clone()),
                _ => {}
            }
        }
        for session in shown {
            if self.debugs.entry(session.clone()).or_default().look(now) {
                self.ask_debug(outbound, &session, DebugAsk::Look);
            }
        }
    }

    pub(super) fn debug_answered(&mut self, session: &SessionId, look: bool, reply: &Value) {
        self.dirty = true;
        let held = self.debugs.entry(session.clone()).or_default();
        let code = reply.pointer("/error/code").and_then(Value::as_i64);
        held.older = code == Some(-32601);
        let result = reply.get("result").cloned();
        let read = result.map(serde_json::from_value::<AcpDebugChanged>);
        let why = match read {
            Some(Ok(changed)) => {
                held.answered(look, changed);
                return self.show_stop(session);
            }
            Some(Err(error)) => format!("{DEBUG_METHOD}: {error}"),
            None if held.older => {
                let fix = &self.update_daemon;
                format!("this Yi is too old to debug · run `{fix}`, then start it again")
            }
            None if !look && code == Some(BUSY) => RESTARTING.to_owned(),
            None => {
                let why = reply.pointer("/error/message").and_then(Value::as_str);
                why.unwrap_or("the debugger did not answer").to_owned()
            }
        };
        held.refuse(look, why.clone());
        if !look {
            self.note(&why);
        }
    }

    pub(super) fn debug_changed(&mut self, session: &SessionId, changed: AcpDebugChanged) {
        let held = self.debugs.entry(session.clone()).or_default();
        held.view.take(changed);
        self.dirty = true;
        self.show_stop(session);
    }

    /// A program that stopped while its debugger has the keys moves the editor panel that is
    /// already open to the line; with none open, enter on the frame opens one.
    fn show_stop(&mut self, session: &SessionId) {
        let state = self.debugs.get(session).map(|held| &held.view.state);
        let paused = state.filter(|state| state.status == DebugStatus::Paused);
        let frame = paused.and_then(|state| state.frames.get(state.frame));
        let place = frame.and_then(DebugFrame::place);
        let place = place.map(|(path, line)| (path.to_owned(), line));
        let Some(pane) = self.debugger_mut().filter(|pane| pane.session == *session) else {
            return;
        };
        if pane.shown == place {
            return;
        }
        pane.shown.clone_from(&place);
        if let (Some((path, line)), true) = (place, self.has_editor()) {
            self.show_line(&path, line, true);
        }
    }

    /// Opens `path` at `line`; `stay` leaves the keys with the debugger.
    fn show_line(&mut self, path: &str, line: u64, stay: bool) {
        if let Some(host) = self.joined() {
            let said = format!("{path}:{line} is on {host}");
            return if stay {
                self.dirty = true
            } else {
                self.note(&said)
            };
        }
        let (home, dir) = (self.state.focused_pane_id(), self.session_dir());
        let zone = self.state.zone;
        let zoomed = self.state.tab().is_some_and(|tab| tab.zoomed);
        let show = super::editor::Show {
            stay,
            ..Default::default()
        };
        if let Err(error) = self.show_file(path, dir, usize::try_from(line).ok(), show) {
            self.note(&error);
        }
        if let (true, Some(home)) = (stay, home) {
            self.state.zone = zone;
            if let Some(tab) = self.state.tab_mut() {
                tab.layout.focus_pane(home);
                tab.zoomed = zoomed;
            }
        }
    }

    fn debugger_mut(&mut self) -> Option<&mut Debugger> {
        match &mut self.state.focused_pane_mut()?.content {
            PaneContent::Debugger(pane) => Some(pane),
            _ => None,
        }
    }

    /// The chat a debugger opened now belongs to: the shown file's, the focused pane's, or the
    /// tab's first.
    fn debug_session(&self) -> Option<SessionId> {
        let file = match self.state.focused_pane().map(|pane| &pane.content) {
            Some(PaneContent::Editor(tabs)) => tabs.draft.session.clone(),
            _ => None,
        };
        let pane = self.state.focused_pane_id();
        let own = || pane.and_then(|pane| self.chat_of(pane));
        let ids = self.state.tab().map(|tab| tab.layout.pane_ids());
        let near = || {
            let mut panes = ids
                .iter()
                .flatten()
                .filter_map(|id| self.state.panes.get(id));
            panes.find_map(|pane| pane.session().cloned())
        };
        file.or_else(own).or_else(near)
    }

    pub(super) fn toggle_debugger(&mut self, outbound: &Outbound) {
        if self.debugger_mut().is_some() {
            return self.apply_action(outbound, Action::ClosePane);
        }
        self.open_debugger();
    }

    /// The tab's debugger pane with the keys, opened beside the focused pane when there is none.
    fn open_debugger(&mut self) -> bool {
        let Some(session) = self.debug_session() else {
            self.note("open a chat first: a program is debugged in its folder");
            return false;
        };
        let found = self.state.tab().and_then(|tab| {
            let mut ids = tab.layout.pane_ids().into_iter();
            ids.find(|id| {
                let content = self.state.panes.get(id).map(|pane| &pane.content);
                matches!(content, Some(PaneContent::Debugger(pane)) if pane.session == session)
            })
        });
        self.state.focus_panes();
        self.dirty = true;
        if let Some(found) = found {
            self.focus_pane(found);
            return true;
        }
        let home = self.state.focused_pane_id();
        self.split_share(Direction::Horizontal, 0.5);
        if self.state.focused_pane_id() == home {
            return false;
        }
        if let Some(pane) = self.state.focused_pane_mut() {
            pane.content = PaneContent::Debugger(Box::new(Debugger::new(session)));
            pane.scroll_from_bottom = 0;
        }
        true
    }

    /// `debug` opens the pane, and `debug LINE` runs what the line names in it.
    pub(super) fn debug_command(&mut self, outbound: &Outbound, query: &str) -> bool {
        let line = match query.strip_prefix("debug") {
            Some("") => "",
            Some(rest) if rest.starts_with(' ') => rest.trim(),
            _ => return false,
        };
        if self.open_debugger() && !line.is_empty() {
            self.send_field(outbound, DebugField::Start, line);
        }
        true
    }

    fn send_field(&mut self, outbound: &Outbound, field: DebugField, typed: &str) {
        let ask = match field.ask(typed) {
            Ok(Some(ask)) => ask,
            Ok(None) => return,
            Err(why) => return self.note(&why),
        };
        if let Some(session) = self.debugger_mut().map(|pane| pane.session.clone()) {
            self.ask_debug(outbound, &session, ask);
        }
    }

    pub(super) fn debug_paste(&mut self, text: &str) -> bool {
        let Some((_, typed)) = self.debugger_mut().and_then(|pane| pane.typing.as_mut()) else {
            return false;
        };
        let line = text.replace(['\r', '\n'], " ");
        typed.extend(line.chars().filter(|c| !c.is_control()));
        self.dirty = true;
        true
    }

    /// A key the debugger pane, or a file being debugged, takes before the console's own.
    pub(super) fn debug_key(&mut self, outbound: &Outbound, key: &KeyEvent) -> bool {
        if chord(key) {
            return false;
        }
        if self.on_editor() {
            return self.file_key(outbound, key);
        }
        let Some(pane) = self.debugger_mut() else {
            return false;
        };
        if let Some((_, typed)) = &mut pane.typing {
            match key.code {
                KeyCode::Char(c) => typed.push(c),
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Esc => pane.typing = None,
                KeyCode::Enter => {
                    let Some((field, typed)) = pane.typing.take() else {
                        return true;
                    };
                    if field == DebugField::Eval && !typed.trim().is_empty() {
                        pane.typing = Some((DebugField::Eval, String::new()));
                    }
                    self.send_field(outbound, field, &typed);
                }
                _ => return false,
            }
            self.dirty = true;
            return true;
        }
        match (function_key(key), key.code) {
            (Some(control), _) | (None, KeyCode::Char(control)) => {
                self.debug_letter(outbound, control);
            }
            (_, KeyCode::Up) => pane.step(-1),
            (_, KeyCode::Down) => pane.step(1),
            (_, KeyCode::Home) => {
                pane.go(0);
            }
            (_, KeyCode::End) => {
                pane.go(usize::MAX);
            }
            (_, KeyCode::Enter) => self.debug_enter(outbound),
            (_, KeyCode::Backspace | KeyCode::Delete) => self.debug_letter(outbound, 'd'),
            _ => return false,
        }
        self.dirty = true;
        true
    }

    fn debug_letter(&mut self, outbound: &Outbound, key: char) {
        let Some(pane) = self.debugger_mut() else {
            return;
        };
        let (session, picked) = (pane.session.clone(), pane.picked().cloned());
        let state = self.debugs.get(&session).map(|held| &held.view.state);
        let status = state.map_or(&DebugStatus::Idle, |state| &state.status);
        if let Some(ask) = control(key, status) {
            return self.ask_debug(outbound, &session, ask);
        }
        let field = match (key, picked) {
            ('c' | 'r', _) if !status.live() => Some((DebugField::Start, true)),
            ('g', _) => Some((DebugField::Start, true)),
            ('a', _) => Some((DebugField::Start, false)),
            ('e', _) => Some((DebugField::Eval, false)),
            ('w', Some(At::Variable { id, .. })) => {
                let ask = DebugAsk::Watch {
                    expression: id,
                    n: None,
                };
                return self.ask_debug(outbound, &session, ask);
            }
            ('w', _) => Some((DebugField::Watch(None), false)),
            ('i', Some(At::Break(mark))) => Some((DebugField::Condition(mark), false)),
            ('l', Some(At::Break(mark))) => Some((DebugField::Print(mark), false)),
            (' ', Some(At::Break(mark))) => {
                let off = !mark.off;
                let ask = DebugAsk::Break(Breakpoint { off, ..mark });
                return self.ask_debug(outbound, &session, ask);
            }
            ('d', Some(At::Break(mark))) => {
                let ask = toggled(Some(&mark), &mark.path, mark.line);
                return self.ask_debug(outbound, &session, ask);
            }
            ('d', Some(At::Watch(n, _))) => {
                return self.ask_debug(outbound, &session, DebugAsk::Unwatch { n });
            }
            _ => None,
        };
        let Some((field, start)) = field else { return };
        let launch = state.and_then(|state| state.launch.as_ref());
        let typed = match (&field, start) {
            (_, true) => launch.map(|launch| launch.line()),
            (DebugField::Start, _) => Some("attach ".to_owned()),
            (DebugField::Condition(mark), _) => mark.condition.clone(),
            (DebugField::Print(mark), _) => mark.log.clone(),
            _ => None,
        };
        let shown = self.shown_file().filter(|_| start && typed.is_none());
        if let Some(pane) = self.debugger_mut() {
            let typed = typed.or(shown).unwrap_or_default();
            let open = pane.typing.take();
            let kept = open.filter(|(open, _)| start && *open == DebugField::Start);
            pane.typing = kept.or(Some((field, typed)));
        }
    }

    /// The file an open editor panel shows, to run when nothing ran before.
    fn shown_file(&self) -> Option<String> {
        self.state
            .panes
            .values()
            .find_map(|pane| match &pane.content {
                PaneContent::Editor(tabs) => Some(yi_types::debug::quoted(&tabs.path)),
                _ => None,
            })
    }

    fn debug_enter(&mut self, outbound: &Outbound) {
        let Some(pane) = self.debugger_mut() else {
            return;
        };
        let session = pane.session.clone();
        let ask = match pane.picked().cloned() {
            Some(At::Thread(id)) => DebugAsk::Thread { id },
            Some(At::MoreFrames) => DebugAsk::Frames,
            Some(At::RestOfFrames) => {
                pane.unfold();
                return;
            }
            Some(At::Variable { open: None, .. }) => return,
            Some(At::Variable {
                id,
                open: Some(true),
            }) => DebugAsk::Fold { id },
            Some(At::Variable { id, .. } | At::MoreVariables(id)) => DebugAsk::Expand { id },
            Some(At::Watch(n, expression)) => {
                pane.typing = Some((DebugField::Watch(Some(n)), expression));
                return;
            }
            Some(At::Break(mark)) => return self.show_line(&mark.path, mark.line, false),
            Some(At::Frame(n)) => {
                let state = self.debugs.get(&session).map(|held| &held.view.state);
                let frame = state.and_then(|state| state.frames.get(n).cloned());
                self.ask_debug(outbound, &session, DebugAsk::Frame { n });
                if let Some((path, line)) = frame.as_ref().and_then(DebugFrame::place) {
                    self.show_line(path, line, false);
                }
                return;
            }
            None => return,
        };
        self.ask_debug(outbound, &session, ask);
    }

    pub(super) fn debug_press(&mut self, outbound: &Outbound, pane: PaneId, press: Press) {
        self.focus_pane(pane);
        self.dirty = true;
        match press {
            Press::Key(key) => self.debug_letter(outbound, key),
            Press::Row(at) => {
                let Some(pane) = self.debugger_mut() else {
                    return;
                };
                if pane.go(at) {
                    self.debug_enter(outbound);
                }
            }
        }
    }

    /// F9 on a file's line sets or takes off its breakpoint; the other function keys move the
    /// program of the file's own chat.
    fn file_key(&mut self, outbound: &Outbound, key: &KeyEvent) -> bool {
        let KeyCode::F(pressed) = key.code else {
            return false;
        };
        let Some(editor) = self.editor_mut() else {
            return false;
        };
        let (row, session) = (editor.text.cursor().0, editor.draft.session.clone());
        if pressed == 9 {
            if editor.past.is_some() {
                self.note(UNDER_TIMELINE);
            } else if editor.draft.text_hidden() {
                self.note(UNDER_CLASHES);
            } else {
                self.toggle_mark(outbound, row);
            }
            return true;
        }
        let (Some(control_key), Some(session)) = (function_key(key), session) else {
            return false;
        };
        let state = self.debugs.get(&session).map(|held| &held.view.state);
        let status = state.map_or(&DebugStatus::Idle, |state| &state.status);
        match control(control_key, status) {
            Some(ask) => self.ask_debug(outbound, &session, ask),
            None if control_key == 'c' && !status.live() => {
                if self.open_debugger() {
                    self.debug_letter(outbound, 'g');
                }
            }
            None => {}
        }
        self.dirty = true;
        true
    }

    /// The breakpoint on the focused file's `row`, counted from 0, is set or taken off.
    fn toggle_mark(&mut self, outbound: &Outbound, row: usize) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let (path, session) = (editor.real.clone(), editor.draft.session.clone());
        let Some(session) = session else {
            return self.note("start a chat in this file's folder to debug it");
        };
        let line = u64::try_from(row).unwrap_or(u64::MAX).saturating_add(1);
        let held = self.debugs.get(&session);
        let mark = held.and_then(|held| held.view.breakpoint(&path, line));
        let ask = toggled(mark, &path, line);
        self.ask_debug(outbound, &session, ask);
    }

    /// Whether a press landed on a file's line numbers, which is where its breakpoints are.
    pub(super) fn gutter_press(
        &mut self,
        outbound: &Outbound,
        pane: PaneId,
        (x, y): (u16, u16),
    ) -> bool {
        let Some(tabs) = self.tabs_of(pane) else {
            return false;
        };
        let wide = u16::try_from(tabs.gutter()).unwrap_or(u16::MAX);
        let room = tabs.room;
        let inside = (room.x..room.x.saturating_add(wide)).contains(&x)
            && (room.y..room.bottom()).contains(&y)
            && !tabs.draft.text_hidden()
            && tabs.past.is_none();
        let row = usize::from(y.saturating_sub(room.y)).saturating_add(tabs.scroll_top);
        if !inside || row >= tabs.text.lines().len() {
            return false;
        }
        self.toggle_mark(outbound, row);
        self.dirty = true;
        true
    }

    fn has_editor(&self) -> bool {
        let ids = self.state.tab().map(|tab| tab.layout.pane_ids());
        let mut panes = ids
            .iter()
            .flatten()
            .filter_map(|id| self.state.panes.get(id));
        panes.any(|pane| matches!(pane.content, PaneContent::Editor(_)))
    }
}

/// What the debugger says about a file's lines, beside their numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMarks {
    pub breakpoints: Vec<Breakpoint>,
    /// Where the paused program stands, when it is in this file.
    pub stopped: Option<u64>,
}

impl FileMarks {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn of(held: Option<&DebugHeld>, editor: &Editor) -> Self {
        let Some(state) = held.map(|held| &held.view.state) else {
            return Self::default();
        };
        let marks = state.breakpoints.iter();
        let frame = (state.frames.get(state.frame))
            .filter(|_| state.status == DebugStatus::Paused)
            .and_then(DebugFrame::place)
            .filter(|(path, _)| *path == editor.real);
        Self {
            breakpoints: marks.filter(|m| m.path == editor.real).cloned().collect(),
            stopped: frame.map(|(_, line)| line),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn drawn(app: &mut App) -> Result<String, Box<dyn std::error::Error>> {
        drawn_in(app, (60, 20))
    }

    fn drawn_in(
        app: &mut App,
        (wide, tall): (u16, u16),
    ) -> Result<String, Box<dyn std::error::Error>> {
        let held = app.debugs.get(&SessionId("s-1".to_owned()));
        let area = ratatui::layout::Rect::new(0, 0, wide, tall);
        let id = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&id).ok_or("a pane")?;
        let PaneContent::Debugger(pane) = &mut pane.content else {
            return Err("not a debugger".into());
        };
        let (_, lines) = pane.view(held, area, &app.theme);
        let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
        Ok(lines.join("\n"))
    }

    /// Dies with a server older than this console leaving the pane blank, or the console sending
    /// it asks it cannot answer, or going on refusing once a newer one takes its place.
    #[test]
    fn an_older_server_is_named_and_a_newer_one_is_used() -> Result<(), Box<dyn std::error::Error>>
    {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let session = SessionId("s-1".to_owned());
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::Debugger(Box::new(Debugger::new(session.clone())));
        }
        let refusal = json!({"error": {"code": -32601, "message": "_yi/debug: unknown method"}});
        app.debug_answered(&session, true, &refusal);
        let words = "this Yi is too old to debug · run `yi update`, then start it";
        assert!(drawn(&mut app)?.contains(words), "{}", drawn(&mut app)?);
        app.look_debug(None);
        app.debug_answered(&session, true, &json!({"result": {}}));
        assert!(drawn(&mut app)?.contains("nothing runs yet"));
        Ok(())
    }

    /// A console over a server on `take.py`, its debugger pane beside the file, and what it sent.
    fn beside(
        tag: &str,
    ) -> Result<(App, Outbound, std::sync::mpsc::Receiver<String>), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("yi-console-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new(dir.display().to_string(), theme);
        let session = SessionId("s-1".to_owned());
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::Debugger(Box::new(Debugger::new(session.clone())));
        }
        let file = dir.join("take.py");
        std::fs::write(&file, "left = 1\n")?;
        app.show_file(
            &file.display().to_string(),
            String::new(),
            None,
            Default::default(),
        )?;
        std::fs::remove_dir_all(&dir)?;
        app.editor_mut().ok_or("no file")?.draft.session = Some(session);
        app.state.link = crate::model::Link::Connected;
        let (outbound, sent) = Outbound::capture();
        Ok((app, outbound, sent))
    }

    fn asked(sent: &std::sync::mpsc::Receiver<String>) -> Vec<Value> {
        let lines = sent.try_iter();
        let lines = lines.filter_map(|line| serde_json::from_str::<Value>(&line).ok());
        lines.map(|line| line["params"]["do"].clone()).collect()
    }

    /// Dies with a key of the window or the terminal, as ⌃F9, setting a breakpoint or moving the
    /// program too.
    #[test]
    fn a_function_key_in_a_chord_is_not_the_debuggers() -> Result<(), Box<dyn std::error::Error>> {
        use ratatui::crossterm::event::KeyModifiers;
        let (mut app, outbound, sent) = beside("chord")?;
        for held in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
        ] {
            for key in [5, 9, 10, 11] {
                let key = KeyEvent::new(KeyCode::F(key), held);
                assert!(!app.debug_key(&outbound, &key), "{key:?} was taken");
            }
        }
        assert!(app.debug_key(&outbound, &KeyEvent::from(KeyCode::F(9))));
        assert_eq!(asked(&sent), ["break"]);
        Ok(())
    }

    /// Dies with a pane that waits for ever on a look that was refused or never answered, or that
    /// throws away the answer a slow server did send.
    #[test]
    fn a_look_with_no_answer_is_asked_again_and_a_late_answer_is_taken()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::time::Duration;
        let (mut app, outbound, sent) = beside("look")?;
        let at = Duration::from_millis;
        app.pump_debug(&outbound, at(7_000));
        app.pump_debug(&outbound, at(9_999));
        assert_eq!(asked(&sent), ["look"], "one, until it had its time");
        let first = app.next_request;
        app.pump_debug(&outbound, at(10_000));
        assert_eq!(asked(&sent), ["look"]);
        let refusal = json!({"id": app.next_request, "error": {"code": -32000, "message": "busy"}});
        app.reduce_response(&outbound, &refusal);
        app.pump_debug(&outbound, at(13_000));
        assert_eq!(asked(&sent), ["look"], "a refusal may pass");

        for pending in app.pending.values_mut() {
            pending.deadline = pending.deadline.map(|_| std::time::Instant::now());
        }
        app.tick(&outbound);
        let stands = json!({"began": 1, "rev": 1, "status": "paused"});
        let answer = json!({"id": first, "result": {"state": stands}});
        app.reduce_response(&outbound, &answer);
        let held = app.debugs.get(&SessionId("s-1".to_owned()));
        let held = held.ok_or("no debugger")?;
        assert_eq!(held.view.state.status, DebugStatus::Paused);
        assert_eq!(held.refused, None);
        asked(&sent);
        app.pump_debug(&outbound, at(99_000));
        assert!(asked(&sent).is_empty(), "it is known");
        Ok(())
    }

    /// Dies with a look nobody answered never asked again: its time was read from a trace, which
    /// a console that is not traced has none of.
    #[test]
    fn a_tick_asks_again_once_a_look_has_had_its_time() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("tick")?;
        let looks = |sent| asked(sent).iter().filter(|ask| *ask == "look").count();
        app.tick(&outbound);
        app.tick(&outbound);
        assert_eq!(looks(&sent), 1);
        let earlier = app.born.checked_sub(std::time::Duration::from_secs(3));
        app.born = earlier.ok_or("the machine just started")?;
        app.tick(&outbound);
        assert_eq!(looks(&sent), 1, "no answer came");
        Ok(())
    }

    /// Dies with a line drawn or opened for a frame whose line nobody knows, no word of why, or the
    /// same words under every frame of the file.
    #[test]
    fn a_frame_with_no_known_line_says_why_once_and_marks_none()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("frame")?;
        let real = app.editor_mut().ok_or("no file")?.real.clone();
        let frame = |name: &str| json!({"name": name, "path": real, "line": 0, "unbound": "newer"});
        let stands = json!({
            "began": 1, "rev": 1, "status": "paused", "frames": [frame("take"), frame("main")],
        });
        let session = SessionId("s-1".to_owned());
        app.debug_answered(&session, true, &json!({"result": {"state": stands}}));
        let marks = |app: &mut App| -> Result<FileMarks, &str> {
            let held = app.debugs.get(&SessionId("s-1".to_owned())).cloned();
            Ok(FileMarks::of(
                held.as_ref(),
                app.editor_mut().ok_or("no file")?,
            ))
        };
        assert_eq!(marks(&mut app)?.stopped, None);
        app.open_debugger();
        let shown = drawn(&mut app)?;
        assert!(shown.contains("▸ take  take.py  newer"), "{shown}");
        assert!(
            shown
                .lines()
                .any(|row| row.trim_end().ends_with("main  take.py")),
            "{shown}"
        );
        asked(&sent);
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Enter));
        assert_eq!(asked(&sent), ["frame"]);
        assert!(app.debugger_mut().is_some(), "it opened the file");
        Ok(())
    }

    /// Dies with a harness's frames filling a narrow pane, the variables, watches and breakpoints
    /// out of sight under them, or with no key that brings the rest.
    #[test]
    fn a_long_call_stack_leaves_room_for_the_other_lists() -> Result<(), Box<dyn std::error::Error>>
    {
        let (mut app, outbound, sent) = beside("deep")?;
        app.open_debugger();
        let session = SessionId("s-1".to_owned());
        let mut rev = 0;
        let mut stand = |app: &mut App, frames: u64, at: u64, total: Option<u64>| {
            rev += 1;
            let frames: Vec<Value> = (0..frames)
                .map(|n| json!({"name": format!("été::{n}"), "line": 0}))
                .collect();
            let state = json!({
                "began": 1, "rev": rev, "status": "paused", "frames": frames, "frame": at,
                "framesTotal": total,
                "variables": [{"id": "a", "name": "total", "value": "9"}],
                "watches": [{"n": 1, "expression": "total * 2", "value": "18"}],
                "breakpoints": [{"path": "/r/a.rs", "line": 13}],
            });
            app.debug_answered(&session, true, &json!({"result": {"state": state}}));
        };
        stand(&mut app, 5, 0, None);
        assert!(!drawn_in(&mut app, (32, 34))?.contains("[…"), "all five");

        stand(&mut app, 24, 0, None);
        let shown = drawn_in(&mut app, (32, 34))?;
        let has = |shown: &str, row: &str| shown.lines().any(|line| line.trim_end() == row);
        assert!(
            shown.contains("été::4") && !shown.contains("été::5"),
            "{shown}"
        );
        assert!(shown.contains("[… 5 of 24 frames; enter show"), "{shown}");
        for list in ["variables", "watch", "breakpoints"] {
            assert!(has(&shown, list), "{list} is out of sight\n{shown}");
        }

        let enter = KeyEvent::from(KeyCode::Enter);
        app.debugger_mut().ok_or("no pane")?.go(5);
        drawn_in(&mut app, (100, 60))?;
        app.debug_key(&outbound, &enter);
        let shown = drawn_in(&mut app, (100, 60))?;
        assert!(shown.contains("été::23"), "{shown}");
        assert!(!shown.contains("[…"), "{shown}");
        let pane = app.debugger_mut().ok_or("no pane")?;
        assert_eq!(pane.picked(), Some(&At::Frame(5)));
        pane.go(24);
        drawn_in(&mut app, (100, 60))?;
        app.debug_key(&outbound, &enter);
        let shown = drawn_in(&mut app, (100, 60))?;
        assert!(!shown.contains("été::5"), "{shown}");
        let pane = app.debugger_mut().ok_or("no pane")?;
        assert_eq!(pane.picked(), Some(&At::RestOfFrames));
        assert!(asked(&sent).is_empty(), "the frames are here already");

        stand(&mut app, 100, 6, Some(250));
        let shown = drawn_in(&mut app, (100, 60))?;
        assert!(shown.contains("▸ été::6") && !shown.contains("été::7"));
        let cut = "[… 7 of 250 frames; enter shows more (5 at first)]";
        assert!(shown.contains(cut), "{shown}");
        app.debugger_mut().ok_or("no pane")?.go(7);
        drawn_in(&mut app, (100, 60))?;
        app.debug_key(&outbound, &enter);
        drawn_in(&mut app, (100, 60))?;
        app.debugger_mut().ok_or("no pane")?.go(100);
        let shown = drawn_in(&mut app, (100, 60))?;
        assert!(shown.contains("[… 100 of 250 frames"), "{shown}");
        app.debug_key(&outbound, &enter);
        assert_eq!(asked(&sent), ["frames"]);
        Ok(())
    }

    /// Dies with the pick on another list's row once the program pauses again, where `d` takes off
    /// a breakpoint nobody picked.
    #[test]
    fn the_pick_stays_on_what_it_points_at() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("pick")?;
        app.open_debugger();
        let session = SessionId("s-1".to_owned());
        let mark = |line: u64| json!({"path": "/r/é.rs", "line": line, "hits": line});
        let mut rev = 0;
        let mut stand = |app: &mut App, (frames, at): (u64, u64), marks: &[u64]| {
            rev += 1;
            let frames: Vec<Value> = (0..frames)
                .map(|n| json!({"name": format!("f{n}"), "line": 0}))
                .collect();
            let marks: Vec<Value> = marks.iter().copied().map(mark).collect();
            let state = json!({
                "began": 1, "rev": rev, "status": if frames.is_empty() { "running" } else { "paused" },
                "frames": frames, "frame": at, "breakpoints": marks,
                "watches": [{"n": 1, "expression": "a", "value": rev.to_string()}],
            });
            app.debug_answered(&session, true, &json!({"result": {"state": state}}));
            drawn_in(app, (100, 60))
        };
        let pick = |app: &mut App, at: Option<usize>| {
            let pane = app.debugger_mut().ok_or("no pane")?;
            if let Some(at) = at {
                pane.go(at);
            }
            Ok::<_, &str>(pane.picked().cloned())
        };
        let line = |at: Option<At>| match at {
            Some(At::Break(mark)) => Some(mark.line),
            _ => None,
        };
        stand(&mut app, (0, 0), &[13, 14])?;
        let watch = Some(At::Watch(1, "a".to_owned()));
        assert_eq!(
            pick(&mut app, None)?,
            watch,
            "the first row, before a pause"
        );
        stand(&mut app, (24, 8), &[13, 14])?;
        assert_eq!(pick(&mut app, None)?, Some(At::Frame(0)));
        assert_eq!(pick(&mut app, Some(8))?, Some(At::Frame(8)));
        stand(&mut app, (0, 0), &[13, 14])?;
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Char('d')));
        assert!(asked(&sent).is_empty(), "nothing is picked while it runs");
        stand(&mut app, (24, 0), &[13, 14])?;
        assert_eq!(pick(&mut app, None)?, Some(At::Frame(0)));

        for picked in [8, 5] {
            stand(&mut app, (24, 8), &[13, 14])?;
            assert_eq!(pick(&mut app, Some(picked))?, Some(At::Frame(picked)));
            stand(&mut app, (24, 0), &[13, 14])?;
            assert_eq!(pick(&mut app, None)?, Some(At::Frame(0)));
        }

        assert_eq!(pick(&mut app, Some(5))?, Some(At::RestOfFrames));
        stand(&mut app, (3, 1), &[13, 14])?;
        assert_eq!(pick(&mut app, None)?, Some(At::Frame(1)));

        assert_eq!(line(pick(&mut app, Some(4))?), Some(13));
        stand(&mut app, (24, 0), &[13, 14])?;
        assert_eq!(line(pick(&mut app, None)?), Some(13));
        stand(&mut app, (24, 0), &[14])?;
        assert_eq!(
            line(pick(&mut app, None)?),
            Some(14),
            "the next one of its list"
        );
        stand(&mut app, (24, 0), &[])?;
        assert_eq!(pick(&mut app, None)?, Some(At::Frame(0)));
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::End));
        assert_eq!(pick(&mut app, None)?, watch);

        stand(&mut app, (24, 0), &[13])?;
        assert_eq!(pick(&mut app, Some(5))?, Some(At::RestOfFrames));
        for key in [
            KeyCode::Enter,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Char('d'),
        ] {
            app.debug_key(&outbound, &KeyEvent::from(key));
        }
        assert!(asked(&sent).is_empty(), "no row under it was drawn yet");
        Ok(())
    }

    /// Dies with a running program that can be attached to only by one who knows the words.
    #[test]
    fn a_running_program_is_attached_to_by_a_letter() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("attach")?;
        app.open_debugger();
        for key in "a4821".chars() {
            app.debug_key(&outbound, &KeyEvent::from(KeyCode::Char(key)));
        }
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Enter));
        assert_eq!(asked(&sent), ["attach"]);
        Ok(())
    }

    /// Dies with a breakpoint set on a line of the file that nobody sees: its timeline or its
    /// clashes stand over it, and the key or the press said nothing.
    #[test]
    fn a_covered_file_takes_no_breakpoint_and_says_why() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("covered")?;
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let f9 = KeyEvent::from(KeyCode::F(9));
        let press = |app: &mut App| app.gutter_press(&outbound, pane, (0, 0));
        let editor = app.editor_mut().ok_or("no file")?;
        editor.room = ratatui::layout::Rect::new(0, 0, 60, 20);
        let path = editor.path.clone();
        editor.past = Some(Box::new(crate::past_view::PastPane::new(&path, None)));
        assert!(!press(&mut app));
        assert!(app.debug_key(&outbound, &f9));
        let said = app.state.banner.take();
        assert_eq!(
            said.as_deref(),
            Some("Close the timeline to set a breakpoint")
        );
        app.editor_mut().ok_or("no file")?.open_settling();
        assert!(!press(&mut app));
        assert!(app.debug_key(&outbound, &f9));
        let said = app.state.banner.take();
        assert_eq!(
            said.as_deref(),
            Some("Settle this file first, then set a breakpoint")
        );
        assert!(asked(&sent).is_empty());
        app.editor_mut().ok_or("no file")?.draft.settling = None;
        assert!(press(&mut app) && app.debug_key(&outbound, &f9));
        assert_eq!(asked(&sent), ["break", "break"]);
        Ok(())
    }

    /// Dies with a stop throwing out the timeline a person reads in the file it stopped in.
    #[test]
    fn a_stop_leaves_a_timeline_open() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, _outbound, _sent) = beside("stop")?;
        let session = SessionId("s-1".to_owned());
        let editor = app.editor_mut().ok_or("no file")?;
        let (path, real) = (editor.path.clone(), editor.real.clone());
        editor.past = Some(Box::new(crate::past_view::PastPane::new(&path, None)));
        std::fs::create_dir_all(std::path::Path::new(&real).parent().ok_or("no folder")?)?;
        std::fs::write(&real, "left = 1\n")?;
        app.open_debugger();
        let frame = json!({"name": "take", "path": real, "line": 1});
        let stands = json!({"began": 1, "rev": 1, "status": "paused", "frames": [frame]});
        app.debug_answered(&session, true, &json!({"result": {"state": stands}}));
        assert!(app.debugger_mut().is_some_and(|pane| pane.shown.is_some()));
        let mut panes = app.state.panes.values();
        let past = panes
            .any(|pane| matches!(&pane.content, PaneContent::Editor(tabs) if tabs.past.is_some()));
        std::fs::remove_file(&real)?;
        assert!(past);
        Ok(())
    }

    /// Dies with what a person asked lost in silence when the link drops or the server restarts,
    /// or the words gone as soon as the console asks how things stand.
    #[test]
    fn what_a_lost_ask_came_to_is_said_until_the_next_is_answered()
    -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("lost")?;
        let session = SessionId("s-1".to_owned());
        let f9 = KeyEvent::from(KeyCode::F(9));
        let refused = |app: &App| {
            app.debugs
                .get(&session)
                .and_then(|held| held.refused.clone())
        };
        let stands = json!({"result": {"state": {"began": 1, "rev": 1, "status": "idle"}}});
        app.debug_key(&outbound, &f9);
        app.park_prompts();
        assert_eq!(refused(&app).as_deref(), Some(UNSURE));
        asked(&sent);
        app.pump_debug(&outbound, std::time::Duration::from_secs(9));
        assert_eq!(asked(&sent), ["look"], "how it stands is asked again");
        app.debug_answered(&session, true, &stands);
        assert_eq!(refused(&app).as_deref(), Some(UNSURE));
        app.debug_answered(&session, false, &stands);
        assert_eq!(refused(&app), None);
        let busy = json!({"error": {"code": BUSY, "message": "busy"}});
        app.debug_answered(&session, false, &busy);
        assert_eq!(refused(&app).as_deref(), Some(RESTARTING));
        Ok(())
    }

    /// Dies with ⌥d or ⌥⇧F opening another chat's program or lists, or asking for a chat, from a pane
    /// that shows one chat's work.
    #[test]
    fn a_pane_of_one_chats_work_opens_that_chats_others() -> Result<(), Box<dyn std::error::Error>>
    {
        let (mut app, outbound, _sent) = beside("of-chat")?;
        let other = SessionId("s-é".to_owned());
        let lists = Box::new(crate::records::Records::new(other.clone()));
        let review = PaneContent::SessionDiff {
            session: other.clone(),
            scope: crate::model::ReviewScope::Session,
            drawn: None,
            ui: Box::default(),
        };
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        for content in [review, PaneContent::Records(lists)] {
            app.focus_pane(home);
            app.state.focused_pane_mut().ok_or("a pane")?.content = content;
            app.toggle_debugger(&outbound);
            let of = app.debugger_mut().map(|pane| pane.session.clone());
            assert_eq!(of.as_ref(), Some(&other), "{:?}", app.state.banner);
        }
        app.toggle_records(&outbound);
        assert_eq!(app.state.focused_pane_id(), Some(home));
        Ok(())
    }

    fn debugger(app: &App) -> Result<PaneId, &'static str> {
        let mut panes = app.state.panes.iter();
        let own = panes.find(|(_, pane)| matches!(pane.content, PaneContent::Debugger(_)));
        own.map(|(id, _)| *id).ok_or("no debugger")
    }

    fn tell(app: &mut App, state: &Value) {
        let answer = json!({"result": {"state": state}});
        app.debug_answered(&SessionId("s-1".to_owned()), true, &answer);
    }

    /// The last frame sent, and none of those before it.
    fn last(sent: &std::sync::mpsc::Receiver<String>) -> Result<Value, Box<dyn std::error::Error>> {
        let line = sent.try_iter().last().ok_or("nothing was asked")?;
        Ok(serde_json::from_str::<Value>(&line)?["params"].take())
    }

    /// Dies with a press on `run` putting the last launch over a line being typed, which Return
    /// then runs in its place.
    #[test]
    fn a_press_on_run_keeps_the_line_being_typed() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("typed")?;
        let launch = json!({"program": "old.py"});
        tell(
            &mut app,
            &json!({"began": 1, "rev": 1, "status": "exited", "launch": launch}),
        );
        let pane = debugger(&app)?;
        app.debug_press(&outbound, pane, Press::Key('g'));
        for _ in "old.py".chars() {
            app.debug_key(&outbound, &KeyEvent::from(KeyCode::Backspace));
        }
        assert!(app.debug_paste("mine.py --é"));
        app.debug_press(&outbound, pane, Press::Key('g'));
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Enter));
        assert_eq!(last(&sent)?["program"], "mine.py");
        Ok(())
    }

    /// Dies with Return bringing back a breakpoint someone removed while a line was typed for it,
    /// or taking off the condition another app gave it in the meantime.
    #[test]
    fn a_breakpoints_line_goes_with_it() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, outbound, sent) = beside("gone")?;
        let stands = |rev: u64, marks: Value| json!({"began": 1, "rev": rev, "status": "exited", "breakpoints": marks});
        let mark = |on: Value| json!([{"path": "/p/é.py", "line": 3, "condition": on}]);
        tell(&mut app, &stands(1, mark(Value::Null)));
        let pane = debugger(&app)?;
        app.focus_pane(pane);
        drawn(&mut app)?;
        app.debug_press(&outbound, pane, Press::Key('l'));
        tell(&mut app, &stands(2, mark(json!("now > 3"))));
        assert!(app.debug_paste("né"));
        drawn(&mut app)?;
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Enter));
        let set = last(&sent)?;
        assert_eq!(set["log"], "né");
        assert_eq!(set["condition"], "now > 3", "{set}");

        app.debug_press(&outbound, pane, Press::Key('l'));
        assert!(drawn(&mut app)?.contains("print"));
        tell(&mut app, &stands(3, json!([])));
        drawn(&mut app)?;
        app.debug_key(&outbound, &KeyEvent::from(KeyCode::Enter));
        assert!(asked(&sent).is_empty(), "the removed breakpoint came back");
        Ok(())
    }

    /// Dies with a stop taking the keys from the session list, where a person was choosing a chat.
    #[test]
    fn a_stop_leaves_the_keys_where_they_were() -> Result<(), Box<dyn std::error::Error>> {
        use crate::model::Zone;
        let (mut app, _, _) = beside("zone")?;
        let path = app.editor_mut().ok_or("no file")?.real.clone();
        let pane = debugger(&app)?;
        app.focus_pane(pane);
        for (rev, zone) in [(1, Zone::Sidebar), (2, Zone::Panes)] {
            app.state.zone = zone;
            let frame = json!({"name": "take", "path": path, "line": rev});
            tell(
                &mut app,
                &json!({"began": 1, "rev": rev, "status": "paused", "frames": [frame]}),
            );
            assert_eq!(app.state.zone, zone);
            assert_eq!(app.state.focused_pane_id(), Some(pane));
        }
        Ok(())
    }

    /// Dies with a press under a short pane, on whatever is drawn there, stopping the program:
    /// controls that did not fit were still pressed where they would have been.
    #[test]
    fn a_control_that_does_not_fit_takes_no_press() -> Result<(), Box<dyn std::error::Error>> {
        let (mut app, _, _) = beside("short")?;
        tell(&mut app, &json!({"began": 1, "rev": 1, "status": "paused"}));
        let pane = debugger(&app)?;
        app.focus_pane(pane);
        for tall in 0..12 {
            drawn_in(&mut app, (24, tall))?;
            let held = app.debugger_mut().ok_or("no debugger")?;
            let under = held.pressed().filter(|at| at.bottom() > tall).count();
            assert_eq!(under, 0, "in {tall} rows");
        }

        Ok(())
    }
}
