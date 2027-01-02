use std::time::Instant;

use ratatui::crossterm::event::{Event as CtEvent, KeyCode, KeyEvent, KeyModifiers};

use crate::client::Outbound;
use crate::keys::CHORDS;
use crate::model::{Mode, PaneContent, SessionId, Zone};

use super::App;
use super::search::palette_words;

pub enum PaletteEntry {
    Action { index: usize },
    Session(SessionId),
    Place(super::elsewhere::Place),
    Search,
    Line(usize, usize),
}

/// Lines found that the palette lists; its `search files` row counts them all and opens the rest.
const PALETTE_LINES: usize = 8;

impl App {
    pub(super) fn open_navigator(&mut self, query: &str) {
        self.state.mode = Mode::Navigator {
            query: query.to_owned(),
            selected: 0,
        };
        self.dirty = true;
    }

    /// A paste goes where the keys go.
    pub(super) fn paste(&mut self, text: String) {
        match &mut self.state.mode {
            Mode::Navigator { query, selected } => {
                query.extend(text.chars().filter(|c| !c.is_control()));
                *selected = 0;
                self.dirty = true;
            }
            Mode::Code(asked) => {
                asked.words.extend(text.chars().filter(|c| !c.is_control()));
                self.code_words();
            }
            Mode::Normal if self.state.zone == Zone::Panes => {
                let taken = self.settings_paste(&text)
                    || self.commit_paste(&text)
                    || self.comment_paste(&text)
                    || self.editor_paste(&text)
                    || self.search_paste(&text)
                    || self.debug_paste(&text);
                if !taken {
                    self.chat_event(CtEvent::Paste(text));
                }
            }
            _ => {}
        }
    }

    pub fn palette_entries(&self, query: &str) -> Vec<PaletteEntry> {
        if let Some(typed) = query.strip_prefix(super::elsewhere::IN) {
            return self.places(typed);
        }
        if let Some(typed) = query.strip_prefix(super::attach::ATTACH) {
            let chats = self.attachable(typed).into_iter();
            return chats.map(PaletteEntry::Session).collect();
        }
        let needle = query.trim().to_lowercase();
        let mut entries: Vec<PaletteEntry> = CHORDS
            .iter()
            .enumerate()
            .filter(|(_, chord)| chord.action.is_some())
            .filter(|(_, chord)| needle.is_empty() || chord.what.contains(&needle))
            .map(|(index, _)| PaletteEntry::Action { index })
            .collect();
        entries.extend(
            self.navigator_matches(query)
                .into_iter()
                .map(PaletteEntry::Session),
        );
        if palette_words(query).is_some() && self.searched_session().is_some() {
            entries.push(PaletteEntry::Search);
            let files = self.palette_search.iter();
            let files = files.flat_map(|search| search.finder.files().iter().enumerate());
            let lines = files.flat_map(|(at, file)| {
                (0..file.hits.len()).map(move |hit| PaletteEntry::Line(at, hit))
            });
            entries.extend(lines.take(PALETTE_LINES));
        }
        entries
    }

    /// Sessions matching the navigator query, across every root.
    pub fn navigator_matches(&self, query: &str) -> Vec<SessionId> {
        let needle = query.to_lowercase();
        self.state
            .order
            .iter()
            .filter(|id| {
                if needle.is_empty() {
                    return true;
                }
                let Some(row) = self.state.sessions.get(*id) else {
                    return false;
                };
                id.0.to_lowercase().contains(&needle)
                    || row.label().to_lowercase().contains(&needle)
                    || row.root.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect()
    }

    pub(super) fn handle_navigator_key(&mut self, outbound: &Outbound, key: KeyEvent) {
        let Mode::Navigator { query, selected } = &mut self.state.mode else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.state.mode = Mode::Normal;
            }
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Down => *selected = selected.saturating_add(1),
            KeyCode::Backspace => {
                query.pop();
                *selected = 0;
            }
            KeyCode::Enter => {
                let query = query.clone();
                let index = *selected;
                self.state.mode = Mode::Normal;
                let tab = match query.trim() {
                    "mcp" => Some(crate::settings::MCP),
                    "plugins" => Some(crate::settings::PLUGINS),
                    "providers" => Some(crate::settings::PROVIDERS),
                    _ => None,
                };
                if let Some(tab) = tab {
                    self.open_settings(outbound, tab);
                    self.dirty = true;
                    return;
                }
                if self.debug_command(outbound, query.trim()) {
                    self.dirty = true;
                    return;
                }
                if self.run_navigator_command(&query) {
                    self.dirty = true;
                    return;
                }
                let mut entries = self.palette_entries(&query);
                let last = entries.len().saturating_sub(1);
                match (!entries.is_empty()).then(|| entries.swap_remove(index.min(last))) {
                    Some(PaletteEntry::Place(place)) => self.go(outbound, place.go),
                    Some(PaletteEntry::Action { index }) => {
                        if let Some(action) = CHORDS.get(index).and_then(|chord| chord.action) {
                            self.apply_action(outbound, action);
                        }
                    }
                    Some(PaletteEntry::Session(session))
                        if query.starts_with(super::attach::ATTACH) =>
                    {
                        self.attach_chat(&session);
                    }
                    Some(PaletteEntry::Session(session)) => {
                        if let Some(pane_id) = self.state.focused_pane_id() {
                            self.resume_into(outbound, pane_id, &session);
                            self.state.focus_panes();
                        }
                    }
                    Some(PaletteEntry::Search) => {
                        self.open_search();
                        if let Some(search) = self.focused_search() {
                            search.find(query.trim(), Instant::now());
                        }
                    }
                    Some(PaletteEntry::Line(file, hit)) => {
                        let found = self.palette_search.as_ref().and_then(|search| {
                            let file = search.finder.files().get(file)?;
                            let line = file.hits.get(hit)?.line;
                            Some((search.root.clone(), file.path.clone(), line))
                        });
                        if let Some((root, path, line)) = found {
                            self.open_line(root, &path, line);
                        }
                    }
                    None => {}
                }
            }
            _ if crate::keys::direct(&key) == Some(crate::keys::Action::Pin) => {
                let (query, index) = (query.clone(), *selected);
                let entries = self.palette_entries(&query);
                let picked = entries.get(index.min(entries.len().saturating_sub(1)));
                if let Some(PaletteEntry::Session(session)) = picked {
                    let session = session.clone();
                    self.toggle_pin(outbound, &session);
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                query.push(c);
                *selected = 0;
            }
            _ => {}
        }
        self.dirty = true;
    }

    /// `t <path>` opens a file's timeline, `md <path>` / `diff <path>` viewer panes, `nb` swaps the pane
    /// to the notebook view of its session. True when handled.
    pub(super) fn run_navigator_command(&mut self, query: &str) -> bool {
        let (dir, home) = (self.session_dir(), self.state.home.clone());
        let resolve = |path: &str| {
            let path = yi_types::expand_tilde(path, home.as_deref());
            if path.starts_with('/') {
                path
            } else {
                format!("{dir}/{path}")
            }
        };
        if query.trim() == "nb" {
            if let Some(pane) = self.state.focused_pane_mut() {
                let session = pane.session().cloned();
                let notebook = PaneContent::Notebook {
                    session,
                    full: false,
                    drawn: None,
                };
                pane.scroll_from_bottom = 0;
                let left = std::mem::replace(&mut pane.content, notebook);
                self.set_aside(left);
            }
            return true;
        }
        if let Some(pattern) = query.strip_prefix('/') {
            self.find_in_editor(pattern.trim());
            return true;
        }
        if let Some(("e", path)) = query.split_once(' ') {
            self.open_editor(&resolve(path.trim()), dir);
            return true;
        }
        if let Some(("t", path)) = query.split_once(' ') {
            self.open_timeline(&resolve(path.trim()), dir);
            return true;
        }
        let (kind, path) = match query.split_once(' ') {
            Some(("md", path)) => (true, resolve(path.trim())),
            Some(("diff", path)) => (false, resolve(path.trim())),
            _ => return false,
        };
        match std::fs::read_to_string(&path) {
            Ok(source) => {
                self.show_viewer(if kind {
                    PaneContent::Markdown {
                        path,
                        source,
                        workdir: dir,
                        drawn: None,
                    }
                } else {
                    PaneContent::Diff {
                        path,
                        source,
                        workdir: dir,
                        drawn: None,
                    }
                });
            }
            Err(error) => self.note(&format!("{path}: {error}")),
        }
        true
    }

    /// A viewer joins the tab's first panel of its kind, else a new split beside the focused pane,
    /// so `md` and `diff` never take the screen from a lone chat.
    fn show_viewer(&mut self, content: PaneContent) {
        let kind = std::mem::discriminant(&content);
        let found = {
            let state = &self.state;
            state.tabs.get(state.active_tab).and_then(|tab| {
                tab.layout.pane_ids().into_iter().find(|id| {
                    state
                        .panes
                        .get(id)
                        .is_some_and(|pane| std::mem::discriminant(&pane.content) == kind)
                })
            })
        };
        let target = match found {
            Some(id) => {
                if let Some(tab) = self.state.tabs.get_mut(self.state.active_tab) {
                    tab.layout.focus_pane(id);
                    tab.zoomed = false;
                }
                Some(id)
            }
            None => {
                self.state
                    .split_focused(ratatui::layout::Direction::Horizontal);
                self.state.focused_pane_id()
            }
        };
        if let Some(pane) = target.and_then(|id| self.state.panes.get_mut(&id)) {
            pane.scroll_from_bottom = crate::panes::TOP;
            let left = std::mem::replace(&mut pane.content, content);
            self.set_aside(left);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    /// Dies with `e <path>` taking the whole screen: a file opens in a panel beside the chat.
    #[test]
    fn e_opens_a_file_in_a_panel_beside_the_chat() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = crate::app::App::new("/r".to_owned(), theme);
        let chat = app.state.focused_pane_id().ok_or("a pane")?;
        let path = std::env::temp_dir().join(format!("yi-navigator-{}.txt", std::process::id()));
        std::fs::write(&path, "tide\n")?;
        app.run_navigator_command(&format!("e {}", path.display()));
        let kept =
            app.state.panes.get(&chat).is_some_and(|pane| {
                matches!(pane.content, crate::model::PaneContent::Session { .. })
            });
        assert!(kept, "the chat kept the screen");
        assert_eq!(app.state.panes.len(), 2, "the file opened in its own panel");
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    /// Dies with `md`/`diff` taking the whole screen: a viewer opens in a panel beside the chat.
    #[test]
    fn md_reuses_a_viewer_panel_instead_of_the_chat() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = crate::app::App::new("/r".to_owned(), theme);
        let chat = app.state.focused_pane_id().ok_or("a pane")?;
        let first = std::env::temp_dir().join(format!("yi-md-a-{}.md", std::process::id()));
        let second = std::env::temp_dir().join(format!("yi-md-b-{}.md", std::process::id()));
        std::fs::write(&first, "# tide\n")?;
        std::fs::write(&second, "# ebb\n")?;
        assert!(app.run_navigator_command(&format!("md {}", first.display())));
        let kept =
            app.state.panes.get(&chat).is_some_and(|pane| {
                matches!(pane.content, crate::model::PaneContent::Session { .. })
            });
        assert!(kept, "the chat kept the screen");
        assert_eq!(
            app.state.panes.len(),
            2,
            "the viewer opened in its own panel"
        );
        assert!(app.run_navigator_command(&format!("md {}", second.display())));
        assert_eq!(
            app.state.panes.len(),
            2,
            "a second markdown joins the viewer panel"
        );
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
        Ok(())
    }
}
