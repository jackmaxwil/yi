use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::Direction;

use super::{App, MouseKind};
use crate::browser::BrowserPane;
use crate::model::PaneContent;

impl App {
    fn focused_browser(&mut self) -> Option<&mut BrowserPane> {
        match &mut self.state.focused_pane_mut()?.content {
            PaneContent::Browser(browser) => Some(browser),
            _ => None,
        }
    }

    /// Beside the focused pane, at the last local URL its session printed, else the newest
    /// `.html` file it wrote (the console's report view); on a browser pane the chord closes it.
    pub(super) fn open_browser(&mut self) {
        if self.focused_browser().is_some() {
            self.state.close_focused_pane();
            return;
        }
        let session = self.state.focused_session();
        let printed = (session.as_ref())
            .and_then(|id| self.state.chat(id))
            .and_then(|chat| crate::browser::last_local_url(chat.app.sources()));
        let url = printed.or_else(|| {
            let id = session.as_ref()?;
            let diff = self.state.diffs.get(id)?;
            let page = newest_page(
                diff.files
                    .iter()
                    .map(|(path, file)| (path.as_str(), file.turn)),
            )?;
            let root = self.root_of(id);
            Some(format!(
                "file://{}",
                std::path::Path::new(&root).join(page).display()
            ))
        });
        let home = self.state.focused_pane_id();
        self.split_share(Direction::Horizontal, 0.5);
        if self.state.focused_pane_id() == home {
            return;
        }
        if let Some(pane) = self.state.focused_pane_mut() {
            pane.content = PaneContent::Browser(Box::new(BrowserPane::new(url)));
        }
        self.state.focus_panes();
    }

    /// A chip under a reply's fence: a shell block types into the terminal, a page opens beside.
    pub(super) fn press_chip(&mut self, pane: crate::layout::PaneId, cell: usize, ordinal: usize) {
        let looking = self.state.focused_pane_id();
        let (block, cwd) = match self.state.panes.get(&pane).map(|pane| &pane.content) {
            Some(PaneContent::Session {
                chat: Some(chat), ..
            }) => (
                chat.app.chip_block(cell, ordinal),
                chat.app.cwd().to_owned(),
            ),
            _ => (None, String::new()),
        };
        match block {
            Some(yi_tui::markdown::Block::Shell(code)) => {
                self.run_in_terminal(looking, pane, &code)
            }
            Some(yi_tui::markdown::Block::Visual(mime, body)) => {
                self.focus_pane(pane);
                self.open_page(mime, &body);
            }
            Some(yi_tui::markdown::Block::File(path)) => {
                self.focus_pane(pane);
                self.open_pane(
                    linked_page(&cwd, &path).map(|path| format!("file://{}", path.display())),
                );
            }
            None => {}
        }
    }

    /// A reply's html or svg fence as a page, in a browser pane beside the chat that wrote it;
    /// a fence past the cap or a page that cannot be written says so in the pane.
    pub(super) fn open_page(&mut self, mime: &str, body: &str) {
        let url = match body.chars().count() {
            n if n > yi_browser::MAX_FENCE => Err(format!(
                "[page not drawn: the fence is {n} characters, past the {} cap · write it to a \
                 file and link it]",
                yi_browser::MAX_FENCE
            )),
            _ => yi_browser::page_file(&yi_browser::page_html(mime, body))
                .map(|file| format!("file://{}", file.display()))
                .map_err(|error| format!("[page not drawn: {error}]")),
        };
        self.open_pane(url);
    }

    /// A browser pane beside the focused one at `url`, or showing why there is no page.
    pub(super) fn open_pane(&mut self, url: Result<String, String>) -> bool {
        let home = self.state.focused_pane_id();
        self.split_share(Direction::Horizontal, 0.5);
        if self.state.focused_pane_id() == home {
            return false;
        }
        if let Some(pane) = self.state.focused_pane_mut() {
            let mut page = BrowserPane::new(url.as_ref().ok().cloned());
            if let Err(why) = url {
                page.fail(why);
            }
            pane.content = PaneContent::Browser(Box::new(page));
        }
        self.state.focus_panes();
        true
    }

    /// Only the panes the screen shows: a hidden pane's frames wait in Chrome's unacked queue.
    pub(super) fn pump_browsers(&mut self) {
        if !self
            .state
            .panes
            .values()
            .any(|pane| matches!(pane.content, PaneContent::Browser(_)))
        {
            return;
        }
        let (kitty, cell) = (self.kitty, crate::chrome::cell_pixels());
        let shown = crate::hit::drawn(self);
        let state = &mut self.state;
        for id in shown {
            if let Some(PaneContent::Browser(browser)) =
                state.panes.get_mut(&id).map(|pane| &mut pane.content)
            {
                self.dirty |= browser.pump(kitty, cell, &mut state.chrome);
            }
        }
    }

    /// The focused chat's newest html or svg fence or linked picture on screen, live over the rows
    /// it keeps: one page a console, reopened when it changes, dropped once it scrolls away.
    pub(super) fn pump_chat_page(&mut self) {
        let due = (|| {
            let pane = self.state.focused_pane_id()?;
            let PaneContent::Session {
                chat: Some(chat), ..
            } = &self.state.panes.get(&pane)?.content
            else {
                return None;
            };
            let (chip, drawn) =
                (chat.app.run_chips().into_iter().rev()).find_map(|(rect, cell, ordinal)| {
                    match chat.app.chip_block(cell, ordinal)? {
                        yi_tui::markdown::Block::Visual(mime, body) => {
                            Some((rect, Drawn::Fence(mime, body)))
                        }
                        yi_tui::markdown::Block::File(link) => {
                            linked_page(chat.app.cwd(), &link).ok()?;
                            Some((rect, Drawn::Linked(chat.app.cwd().to_owned(), link)))
                        }
                        yi_tui::markdown::Block::Shell(_) => None,
                    }
                })?;
            let inner = self.hits.as_ref()?.rect_of(pane)?;
            let inner = inner.inner(crate::layout::pane_margin(true, false));
            let floor = chat
                .app
                .bottom_area()
                .map_or(inner.bottom(), |bottom| bottom.y);
            let top = chip.y.saturating_add(1);
            let rows = u16::try_from(yi_tui::markdown::VISUAL_ROWS).unwrap_or(1);
            let area = ratatui::layout::Rect {
                x: inner.x.saturating_add(2),
                y: top,
                width: inner.width.saturating_sub(2),
                height: rows.min(floor.saturating_sub(top)),
            };
            let fits = match &drawn {
                Drawn::Fence(_, body) => yi_browser::fits(body),
                Drawn::Linked(_, _) => true,
            };
            (area.height >= 3 && fits).then_some((pane, area, drawn))
        })();
        let Some((pane, area, drawn)) = due else {
            self.state.linked_page_watch.source = None;
            self.dirty |= self.state.chat_page.take().is_some();
            return;
        };
        match drawn {
            Drawn::Fence(mime, body) => {
                self.state.linked_page_watch.source = None;
                let key = crate::browser::body_key(mime, &body);
                let open = matches!(&self.state.chat_page, Some((at, page)) if *at == pane && page.shows(key));
                if !open {
                    self.state.chat_page = crate::browser::NotebookPage::open(mime, &body, key)
                        .ok()
                        .map(|page| (pane, page));
                    self.dirty = true;
                }
            }
            Drawn::Linked(cwd, link) => self.pump_linked_page(pane, cwd, link),
        }
        if !self.kitty {
            return;
        }
        let cell = crate::chrome::cell_pixels();
        let state = &mut self.state;
        if let Some((_, page)) = &mut state.chat_page {
            self.dirty |= page.pump(area, cell, &mut state.chrome);
        }
    }

    /// The focused notebook's newest html or svg display, when no newer cell made a plot: one
    /// page in the engine, reopened only when the display changes, dropped when none is due.
    pub(super) fn pump_notebook_page(&mut self) {
        let due = (|| {
            let pane = self.state.focused_pane_id()?;
            let PaneContent::Notebook {
                session: Some(session),
                ..
            } = &self.state.panes.get(&pane)?.content
            else {
                return None;
            };
            let cells = crate::panes::notebook_cells(&self.state.notebooks, session);
            let cell = (cells.iter().rev())
                .find(|cell| !cell.images.is_empty() || !cell.displays.is_empty())?;
            let (mime, body) = cell.displays.last().filter(|_| cell.images.is_empty())?;
            let shown = cell.displays.len().to_string();
            let key = crate::browser::body_key(&cell.call_id, &shown);
            let open = matches!(&self.state.notebook_page, Some((at, page)) if *at == pane && page.shows(key));
            let fresh = (!open).then(|| (mime.clone(), body.clone(), key));
            Some((pane, fresh, crate::notebook_half(self, pane)?))
        })();
        let Some((pane, fresh, area)) = due else {
            self.dirty |= self.state.notebook_page.take().is_some();
            return;
        };
        if let Some((mime, body, key)) = fresh {
            self.state.notebook_page = crate::browser::NotebookPage::open(&mime, &body, key)
                .ok()
                .map(|page| (pane, page));
            self.dirty = true;
        }
        if !self.kitty {
            return;
        }
        let cell = crate::chrome::cell_pixels();
        let state = &mut self.state;
        if let Some((_, page)) = &mut state.notebook_page {
            self.dirty |= page.pump(area, cell, &mut state.chrome);
        }
    }

    pub(super) fn browser_key(&mut self, key: &KeyEvent) -> bool {
        let taken = self
            .focused_browser()
            .is_some_and(|browser| browser.key(key));
        self.dirty |= taken;
        taken
    }

    pub(super) fn browser_paste(&mut self, text: &str) -> bool {
        let Some(browser) = self.focused_browser() else {
            return false;
        };
        browser.paste(text);
        true
    }

    /// A press on a browser pane focuses it before the page sees the click; a drag and its
    /// release go to the page only when its press began there.
    pub(super) fn browser_mouse(&mut self, kind: MouseKind, x: u16, y: u16) -> bool {
        let cell = crate::chrome::cell_pixels();
        if let Some((_, page)) = &mut self.state.chat_page
            && page.mouse(kind, x, y, cell)
        {
            self.dirty = true;
            return true;
        }
        let held = matches!(kind, MouseKind::Drag | MouseKind::Up);
        let id = match held {
            true => self.state.panes.iter().find_map(|(id, pane)| {
                matches!(&pane.content, PaneContent::Browser(page) if page.pressed()).then_some(*id)
            }),
            false => self.hits.as_ref().and_then(|hits| hits.pane_at(x, y)),
        };
        let Some(id) = id else {
            return false;
        };
        let cell = crate::chrome::cell_pixels();
        let Some(PaneContent::Browser(browser)) =
            self.state.panes.get_mut(&id).map(|pane| &mut pane.content)
        else {
            return false;
        };
        if !browser.mouse(kind, x, y, cell) {
            return false;
        }
        if kind == MouseKind::Down {
            if let Some(tab) = self.state.tab_mut() {
                tab.layout.focus_pane(id);
            }
            self.state.focus_panes();
            self.dirty = true;
        }
        true
    }

    /// An overlay takes every mouse event, so a press the page still holds can never see its
    /// release; ending it in Chrome returns drags to the console when the overlay closes.
    pub(super) fn release_browser_presses(&mut self) {
        let cell = crate::chrome::cell_pixels();
        for pane in self.state.panes.values_mut() {
            if let PaneContent::Browser(browser) = &mut pane.content {
                browser.release(cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    /// Dies with the browser chord reaching a third party unasked: with no local address to open,
    /// the pane waits for the owner to type one.
    #[test]
    fn a_browser_with_no_local_url_opens_the_bar() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.open_browser();
        let page = app
            .state
            .panes
            .values_mut()
            .find_map(|pane| match &mut pane.content {
                PaneContent::Browser(page) => Some(page),
                _ => None,
            })
            .ok_or("no browser pane")?;
        let (_, lines) = page.view(Rect::new(0, 0, 40, 6), true, &theme);
        let bar = lines.first().map(ToString::to_string).unwrap_or_default();
        assert!(
            bar.ends_with('\u{258f}'),
            "the bar is open for typing: {bar:?}"
        );
        assert!(
            !bar.contains("google"),
            "an address nobody asked for: {bar:?}"
        );
        Ok(())
    }

    /// Dies with the browser chord opening nothing, or an older report, when the session printed
    /// no local address but wrote a page in its latest turn.
    #[test]
    fn the_browser_chord_opens_the_newest_page_the_session_wrote()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        let id = crate::model::SessionId("s1".to_owned());
        let pane = app.state.focused_pane_mut().ok_or("no pane")?;
        pane.content = PaneContent::Session {
            session: Some(id.clone()),
            chat: None,
        };
        let file = |turn| crate::model::FileDiff {
            patch: String::new(),
            added: 1,
            removed: 0,
            tracked: true,
            serving: None,
            turn,
        };
        let files = vec![
            ("new.html".to_owned(), file(2)),
            ("old.html".to_owned(), file(1)),
        ];
        let diff = crate::model::SessionDiff {
            files,
            ..Default::default()
        };
        app.state.diffs.insert(id, diff);
        app.open_browser();
        let page = app
            .state
            .panes
            .values_mut()
            .find_map(|pane| match &mut pane.content {
                PaneContent::Browser(page) => Some(page),
                _ => None,
            })
            .ok_or("no browser pane")?;
        let (_, lines) = page.view(Rect::new(0, 0, 80, 6), true, &theme);
        let bar = lines.first().map(ToString::to_string).unwrap_or_default();
        assert!(bar.contains("file:///r/new.html"), "{bar:?}");
        Ok(())
    }
}

enum Drawn {
    Fence(&'static str, String),
    Linked(String, String),
}

#[derive(Clone, PartialEq, Eq)]
struct LinkedPageSource {
    pane: crate::layout::PaneId,
    cwd: String,
    link: String,
}

type LinkedPageUpdate = Result<Option<(u64, String)>, String>;

pub(crate) struct LinkedPageWatch {
    source: Option<LinkedPageSource>,
    pending: Option<(
        LinkedPageSource,
        std::sync::mpsc::Receiver<LinkedPageUpdate>,
    )>,
    next: std::time::Instant,
    key: Option<u64>,
    error: Option<String>,
}

impl Default for LinkedPageWatch {
    fn default() -> Self {
        Self {
            source: None,
            pending: None,
            next: std::time::Instant::now(),
            key: None,
            error: None,
        }
    }
}

impl App {
    fn pump_linked_page(&mut self, pane: crate::layout::PaneId, cwd: String, link: String) {
        let source = LinkedPageSource { pane, cwd, link };
        let watch = &mut self.state.linked_page_watch;
        if watch.source.as_ref() != Some(&source) {
            watch.source = Some(source.clone());
            watch.key = None;
            watch.error = None;
            watch.next = std::time::Instant::now();
            self.dirty |= self.state.chat_page.take().is_some();
        }
        let finished = watch
            .pending
            .as_ref()
            .and_then(|(_, receiver)| match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("page reader stopped".to_owned()))
                }
            });
        if let Some(result) = finished
            && let Some((requested, _)) = watch.pending.take()
            && requested == source
        {
            match result {
                Ok(Some((key, html))) => {
                    match crate::browser::NotebookPage::open("text/html", &html, key) {
                        Ok(page) => {
                            watch.key = Some(key);
                            watch.error = None;
                            self.state.chat_page = Some((pane, page));
                            self.dirty = true;
                        }
                        Err(error) => {
                            watch.key = Some(key);
                            self.dirty |= self.state.chat_page.take().is_some();
                            let error = error.to_string();
                            if watch.error.as_ref() != Some(&error) {
                                watch.error = Some(error.clone());
                                self.note(&format!("[page not drawn: {error}]"));
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    watch.key = None;
                    self.dirty |= self.state.chat_page.take().is_some();
                    if watch.error.as_ref() != Some(&error) {
                        watch.error = Some(error.clone());
                        self.note(&format!("[page not drawn: {error}]"));
                    }
                }
            }
        }
        let watch = &mut self.state.linked_page_watch;
        if watch.pending.is_none() && std::time::Instant::now() >= watch.next {
            watch.next = std::time::Instant::now() + std::time::Duration::from_secs(1);
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let requested = source.clone();
            let key = watch.key;
            let started = std::thread::Builder::new()
                .name("linked-page".to_owned())
                .spawn(move || {
                    let _ = sender.send(read_linked_page(&requested.cwd, &requested.link, key));
                });
            match started {
                Ok(_) => watch.pending = Some((source, receiver)),
                Err(error) => self.note(&format!("[page not drawn: {error}]")),
            }
        }
    }
}

fn read_linked_page(cwd: &str, link: &str, previous: Option<u64>) -> LinkedPageUpdate {
    let path = linked_page(cwd, link)?;
    let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
    let modified = metadata.modified().map_err(|error| error.to_string())?;
    let key = crate::browser::body_key(
        "file",
        &format!("{}{modified:?}{}", path.display(), metadata.len()),
    );
    if previous == Some(key) {
        return Ok(None);
    }
    crate::browser::picture_html(&path)
        .map(|html| Some((key, html)))
        .map_err(|error| error.to_string())
}

/// A reply's linked page under the chat's folder, or why it is refused: the link is the model's
/// words, so an absolute path, a `..` or a symlink out of the folder opens nothing.
fn linked_page(cwd: &str, link: &str) -> Result<std::path::PathBuf, String> {
    let path = std::path::Path::new(link);
    let refused = || format!("[page not opened: {link} is outside {cwd}]");
    let inside = path
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    if !inside {
        return Err(refused());
    }
    let root =
        std::fs::canonicalize(cwd).map_err(|error| format!("[page not opened: {cwd}: {error}]"))?;
    let real = std::fs::canonicalize(root.join(path))
        .map_err(|error| format!("[page not opened: {link}: {error}]"))?;
    real.starts_with(&root).then_some(real).ok_or_else(refused)
}

/// The `.html` file written in the latest turn, the last of them when a turn wrote several.
fn newest_page<'p>(written: impl Iterator<Item = (&'p str, u64)>) -> Option<&'p str> {
    written
        .filter(|(path, _)| path.to_ascii_lowercase().ends_with(".html"))
        .enumerate()
        .max_by_key(|(at, (_, turn))| (*turn, *at))
        .map(|(_, (path, _))| path)
}

#[cfg(test)]
mod page_tests {
    #[test]
    fn a_late_linked_page_never_replaces_the_new_link() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = super::App::new("/not-a-project".to_owned(), theme);
        let pane = app.state.focused_pane_id().ok_or("no pane")?;
        let old = super::LinkedPageSource {
            pane,
            cwd: "/not-a-project".into(),
            link: "old.html".into(),
        };
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        app.state.linked_page_watch.source = Some(old.clone());
        app.state.linked_page_watch.pending = Some((old, receiver));
        for _ in 0..100 {
            app.pump_linked_page(pane, "/not-a-project".into(), "new.html".into());
        }
        assert!(app.state.linked_page_watch.pending.is_some());
        sender.send(Ok(Some((1, "<h1>old page</h1>".into()))))?;
        app.pump_linked_page(pane, "/not-a-project".into(), "new.html".into());
        assert!(
            app.state.chat_page.is_none(),
            "a late old page replaced the new link"
        );
        Ok(())
    }

    #[test]
    fn a_linked_page_updates_when_its_file_changes_and_refuses_a_retargeted_link()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("yi-page-watch-{}", std::process::id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("report.html"), "first")?;
        let cwd = project.to_string_lossy();
        let (key, first) = super::read_linked_page(&cwd, "report.html", None)?.ok_or("no page")?;
        assert_eq!(first, "first");
        assert!(super::read_linked_page(&cwd, "report.html", Some(key))?.is_none());
        std::fs::write(project.join("report.html"), "second page")?;
        let (changed, second) =
            super::read_linked_page(&cwd, "report.html", Some(key))?.ok_or("no update")?;
        assert_ne!(changed, key);
        assert_eq!(second, "second page");
        std::fs::write(root.join("outside.html"), "outside")?;
        std::fs::remove_file(project.join("report.html"))?;
        std::os::unix::fs::symlink(root.join("outside.html"), project.join("report.html"))?;
        assert!(super::read_linked_page(&cwd, "report.html", Some(changed)).is_err());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    /// Dies with the browser key opening an older report, or a written `.rs` file as a page.
    #[test]
    fn the_newest_written_html_file_is_the_page_the_browser_key_opens() {
        let written = [
            ("a.html", 2),
            ("src/lib.rs", 5),
            ("out/b.HTML", 4),
            ("c.html", 4),
        ];
        assert_eq!(super::newest_page(written.into_iter()), Some("c.html"));
        assert_eq!(super::newest_page([("x.rs", 1)].into_iter()), None);
    }

    /// Dies with a reply's link (the model's words, maybe a fetched page's) opening a page
    /// outside the chat's folder: by an absolute path, a `..`, or a symlink out.
    #[test]
    fn a_linked_page_opens_only_inside_the_chats_folder() -> Result<(), Box<dyn std::error::Error>>
    {
        let base = std::env::temp_dir().join(format!("yi-linked-{}", std::process::id()));
        let cwd = base.join("project");
        std::fs::create_dir_all(cwd.join("out"))?;
        std::fs::write(cwd.join("out/report.html"), "<p>tide</p>")?;
        std::fs::write(base.join("other.html"), "<p>key</p>")?;
        std::os::unix::fs::symlink(base.join("other.html"), cwd.join("out.html"))?;
        let cwd_text = cwd.display().to_string();
        let opened = super::linked_page(&cwd_text, "out/report.html")?;
        assert!(opened.ends_with("project/out/report.html"), "{opened:?}");
        let outside = base.join("other.html").display().to_string();
        for link in [
            "../other.html",
            outside.as_str(),
            "out.html",
            "out/../../other.html",
        ] {
            assert!(super::linked_page(&cwd_text, link).is_err(), "{link}");
        }
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }
}
