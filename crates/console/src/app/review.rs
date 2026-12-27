use agent_client_protocol_schema::v2 as acp;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;
use yi_tui::port::SessionPort;
use yi_types::history::HistoryRow;

use crate::layout::PaneId;
use crate::model::{PaneContent, ReviewScope, SessionId};
use crate::panes::ReviewPick;

use super::App;

impl App {
    pub(super) fn on_review(&self) -> Option<SessionId> {
        match &self.state.focused_pane()?.content {
            PaneContent::SessionDiff { session, .. } => Some(session.clone()),
            _ => None,
        }
    }

    pub(super) fn on_notebook(&self) -> bool {
        self.state
            .focused_pane_id()
            .and_then(|id| self.state.panes.get(&id))
            .is_some_and(|pane| matches!(pane.content, PaneContent::Notebook { .. }))
    }

    /// The chips in their order; uncommitted work is one once the host has told of it.
    fn next_scope(&self, session: &SessionId, scope: ReviewScope) -> ReviewScope {
        let told = (self.state.diffs.get(session)).is_some_and(|diff| diff.commit.shown.is_some());
        match scope {
            ReviewScope::Session if told => ReviewScope::Uncommitted,
            scope => scope.next(),
        }
    }

    /// A click on a scope chip switches the scope; on a file row it selects that file and the body
    /// scrolls to it on the next draw.
    pub(super) fn review_pick(&mut self, pane: PaneId, pick: ReviewPick) {
        self.focus_pane(pane);
        let Some(PaneContent::SessionDiff {
            session, scope, ui, ..
        }) = self
            .state
            .panes
            .get_mut(&pane)
            .map(|pane| &mut pane.content)
        else {
            return;
        };
        let session = session.clone();
        ui.touched = true;
        match pick {
            ReviewPick::Tick(at) => self.commit_press(&session, at, true),
            ReviewPick::File(at) if *scope == ReviewScope::Uncommitted => {
                self.commit_press(&session, at, false);
            }
            ReviewPick::Scope(next) => {
                *scope = next;
                ui.jump = Some(0);
                self.diff_mut(&session).selected = 0;
                self.refresh_branch(&session);
            }
            ReviewPick::File(index) => {
                ui.jump = Some(index);
                self.diff_mut(&session).selected = index;
            }
            ReviewPick::Line(file, line) => return self.comment_press(pane, file, line),
        }
        self.dirty = true;
    }

    fn land(&mut self, session: &SessionId, title: &str) {
        let chat = self.state.chats_mut(session).into_iter().next();
        let sent = chat.map(|chat| {
            let land = super::port::PortRequest::Slash(format!("land {title}"));
            chat.port.queue.push(land);
        });
        self.note(if sent.is_some() {
            "landing: the gate's jobs show in the status row as they run"
        } else {
            "no chat holds this session, so nothing was sent to land"
        });
    }

    pub(super) fn review_key(&mut self, key: KeyEvent) {
        let Some(session) = self.on_review() else {
            return;
        };
        let connected = self.connected();
        let diff = self.diff_mut(&session);
        let stop = std::mem::take(&mut diff.bring.armed);
        let land = diff.land_armed.take();
        if key.code == KeyCode::Char('y') && (key.modifiers - KeyModifiers::SHIFT).is_empty() {
            if stop && connected {
                return diff.bring.stop();
            }
            if stop {
                return self.note(super::commit::OFFLINE);
            }
            if let Some(title) = land {
                return self.land(&session, &title);
            }
        }
        if self.commit_key(key) || self.comment_key(&session, key) {
            return;
        }
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return;
        }
        let next = self
            .state
            .focused_pane()
            .and_then(|pane| match &pane.content {
                PaneContent::SessionDiff { scope, .. } => Some(self.next_scope(&session, *scope)),
                _ => None,
            });
        let Some(PaneContent::SessionDiff { scope, ui, .. }) =
            self.state.focused_pane_mut().map(|pane| &mut pane.content)
        else {
            return;
        };
        ui.touched = true;
        if key.code == KeyCode::Char('s') {
            *scope = next.unwrap_or_default();
        }
        let scope = *scope;
        let diff = self.diff_mut(&session);
        // Invariant: the list the selection indexes can shrink under it (a scope switch, a
        // refresh), so every use clamps, as the view that draws the `▸` does.
        let files = crate::render::review_files(diff, scope);
        diff.selected = diff.selected.min(files.len().saturating_sub(1));
        match key.code {
            KeyCode::Char('s') => {
                diff.selected = 0;
                self.refresh_branch(&session);
            }
            KeyCode::Up => diff.selected = diff.selected.saturating_sub(1),
            KeyCode::Down => {
                diff.selected = diff
                    .selected
                    .saturating_add(1)
                    .min(files.len().saturating_sub(1));
            }
            KeyCode::Char('w') => {
                let chosen = files.into_iter().nth(diff.selected);
                if let Some((path, patch)) = chosen {
                    let lines = crate::render::hunk_lines(&patch);
                    self.diff_mut(&session).why_due = Some((path, lines));
                }
            }
            KeyCode::Char('b' | 'B') => {
                self.bring_key(&session, key.code == KeyCode::Char('B'));
            }
            KeyCode::Char('l') => {
                let row = self.state.sessions.get(&session);
                match row.and_then(|row| row.name.clone()) {
                    Some(title) => self.diff_mut(&session).land_armed = Some(title),
                    None => self.note("this session has no title yet: /land <title> in its chat"),
                }
            }
            _ => {}
        }
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Char('s')) {
            let at = self.diff_mut(&session).selected;
            if let Some(PaneContent::SessionDiff { ui, .. }) =
                self.state.focused_pane_mut().map(|pane| &mut pane.content)
            {
                ui.jump = Some(at);
            }
        }
        self.dirty = true;
    }

    /// The file a review of `session` has picked, by the name its patch gives it.
    pub(super) fn reviewed(&mut self, session: &SessionId) -> Option<String> {
        let Some(PaneContent::SessionDiff { scope, .. }) =
            self.state.focused_pane().map(|pane| &pane.content)
        else {
            return None;
        };
        let scope = *scope;
        let diff = self.diff_mut(session);
        let files = crate::render::review_files(diff, scope);
        let at = diff.selected.min(files.len().saturating_sub(1));
        files.into_iter().nth(at).map(|(path, _)| path)
    }

    pub(super) fn refresh_branch(&mut self, session: &SessionId) {
        let diff = self.diff_mut(session);
        diff.branch_due = true;
        diff.commit.ask(crate::commit::Ask::Changes);
        self.look_bring(session);
    }

    pub(super) fn ask_branches(&mut self, outbound: &crate::client::Outbound) {
        let whys: Vec<(SessionId, (String, Vec<u32>))> = self
            .state
            .diffs
            .iter_mut()
            .filter_map(|(id, diff)| diff.why_due.take().map(|due| (id.clone(), due)))
            .collect();
        for (session, (path, lines)) in whys {
            self.send_request(
                outbound,
                super::RequestKind::Why(session.clone()),
                "_yi/why",
                serde_json::json!({"sessionId": session.0, "path": path, "lines": lines}),
            );
        }
        let due: Vec<SessionId> = self
            .state
            .diffs
            .iter_mut()
            .filter_map(|(id, diff)| std::mem::take(&mut diff.branch_due).then(|| id.clone()))
            .collect();
        self.send_brings(outbound);
        for session in due {
            self.send_request(
                outbound,
                super::RequestKind::BranchDiff(session.clone()),
                "_yi/branch_diff",
                serde_json::json!({"sessionId": session.0}),
            );
        }
    }

    pub(super) fn absorb_rewind(&mut self, session: &SessionId, result: &Value) {
        self.redraw_branch(session);
        if let Some(restored) = result.get("restored").and_then(Value::as_str) {
            self.note(&format!("files: {restored}"));
        }
        if let Some(unsent) = result.get("unsent").and_then(Value::as_str) {
            for chat in self.state.chats_mut(session) {
                chat.app.set_draft_if_empty(unsent);
            }
        }
    }

    pub(super) fn absorb_why(&mut self, session: &SessionId, result: &Value) {
        let Some(path) = result.get("path").and_then(Value::as_str) else {
            return;
        };
        let answers = result.get("answers").and_then(Value::as_array);
        let mut lines: Vec<String> = answers
            .into_iter()
            .flatten()
            .map(|answer| {
                let line = answer.get("line").and_then(Value::as_u64).unwrap_or(0);
                let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
                if answer.get("uncommitted").is_some() {
                    let by = answer.get("by").cloned();
                    let by = by.and_then(|by| serde_json::from_value::<HistoryRow>(by).ok());
                    let by = by
                        .map(|by| format!(" · {}", by.wrote()))
                        .unwrap_or_default();
                    return format!("  ↳ L{line} not committed yet, so no chain{by}");
                }
                if let Some(error) = answer.get("error").and_then(Value::as_str) {
                    let first = error.lines().next().unwrap_or(error);
                    return format!("  ↳ L{line} no chain: {first}");
                }
                let mut row = format!("  ↳ L{line} {} {}", text("commit"), text("subject"));
                for (label, key) in [("todo", "todo"), ("goal", "goal")] {
                    if !text(key).is_empty() {
                        row.push_str(&format!(" · {label} {}", text(key)));
                    }
                }
                row
            })
            .collect();
        let unasked = result.get("unasked").and_then(Value::as_array);
        if let Some(next) = unasked.and_then(|rest| rest.first()) {
            let kept = answers.map_or(0, Vec::len);
            let total = kept.saturating_add(unasked.map_or(0, Vec::len));
            let cap = result.get("cap").and_then(Value::as_u64).unwrap_or(0);
            lines.push(format!(
                "  […] {kept} of {total} hunks asked (_yi/why answers {cap} a call); the next: yi why {path}:{next}"
            ));
        }
        self.diff_mut(session).why.insert(path.to_owned(), lines);
        self.dirty = true;
    }

    pub(super) fn absorb_branch(&mut self, session: &SessionId, result: &Value) {
        self.diff_mut(session).branch = serde_json::from_value(result.clone()).ok();
        self.dirty = true;
    }

    pub(super) fn absorb_review(&mut self, session: &SessionId, update: &acp::SessionUpdate) {
        match update {
            acp::SessionUpdate::StateUpdate(acp::StateUpdate::Running(_)) => {
                let diff = self.diff_mut(session);
                diff.turn = diff.turn.saturating_add(1);
            }
            acp::SessionUpdate::StateUpdate(acp::StateUpdate::Idle(_)) => {
                let reviewing = self.state.panes.values().any(|pane| {
                    matches!(&pane.content, PaneContent::SessionDiff { session: bound, .. } if bound == session)
                });
                if reviewing {
                    self.refresh_branch(session);
                }
                self.past_reread(session);
            }
            acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate {
                title: agent_client_protocol_schema::MaybeUndefined::Value(title),
                raw_input: agent_client_protocol_schema::MaybeUndefined::Value(input),
                ..
            }) if title == "read" => {
                if let Some(path) = input.get("path").and_then(Value::as_str) {
                    let reads = &mut self.diff_mut(session).reads;
                    let count = reads.entry(path.to_owned()).or_default();
                    *count = count.saturating_add(1);
                }
            }
            _ => {}
        }
    }

    pub(super) fn serving(&self, session: &SessionId) -> Option<String> {
        let list = self.state.chat(session)?.port.todo_list()?;
        list.running().map(|item| item.label.as_str().to_owned())
    }
}
