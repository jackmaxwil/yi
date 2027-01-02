use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::Direction;

use super::{App, MouseKind};
use crate::browser::{BrowserPane, NotebookPage};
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
            Some(yi_tui::markdown::Block::Picture(mime, data)) => {
                self.focus_pane(pane);
                let html = yi_browser::picture_page(&mime, &data);
                self.open_pane(
                    yi_browser::page_file(&yi_browser::page_html("text/html", &html))
                        .map(|file| format!("file://{}", file.display()))
                        .map_err(|error| format!("[picture not drawn: {error}]")),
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

    /// A picture shown as its own pixels beside the focused pane, never through the page engine.
    pub(super) fn open_picture(&mut self, path: &std::path::Path) -> bool {
        let home = self.state.focused_pane_id();
        self.split_share(Direction::Horizontal, 0.5);
        if self.state.focused_pane_id() == home {
            return false;
        }
        if let Some(pane) = self.state.focused_pane_mut() {
            pane.content = PaneContent::Browser(Box::new(BrowserPane::picture(path)));
        }
        self.state.focus_panes();
        true
    }

    /// Only the panes the screen shows: a page behind another tab rests, as no one sees it.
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
        for (id, pane) in &mut state.panes {
            let PaneContent::Browser(browser) = &mut pane.content else {
                continue;
            };
            match shown.contains(id) {
                true => self.dirty |= browser.pump(kitty, cell, &mut state.chrome),
                false => browser.rest(),
            }
        }
    }

    /// The focused chat's newest html or svg fence or linked file on screen, live over the rows
    /// it keeps: one page a console, reopened when it changes, dropped once it scrolls away.
    pub(super) fn pump_chat_page(&mut self) {
        let due = (|| {
            let pane = self.state.focused_pane_id()?;
            let PaneContent::Session {
                chat: Some(chat), ..
            } = &mut self.state.panes.get_mut(&pane)?.content
            else {
                return None;
            };
            let app = &chat.app;
            let pages = &mut chat.pages;
            pages.observe(app.history_stamp());
            let (chip, drawn) =
                (app.run_chips().into_iter().rev()).find_map(|(rect, cell, ordinal)| match app
                    .chip_block(cell, ordinal)?
                {
                    yi_tui::markdown::Block::Visual(mime, body) => {
                        Some((rect, Drawn::Fence(mime, body)))
                    }
                    yi_tui::markdown::Block::File(link) => pages
                        .linked((cell, ordinal), app.cwd(), &link)
                        .map(|(path, key)| (rect, Drawn::Linked(path, key))),
                    yi_tui::markdown::Block::Picture(..) | yi_tui::markdown::Block::Shell(_) => {
                        None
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
                Drawn::Linked(..) => true,
            };
            if area.height < 3 || !fits {
                return None;
            }
            let key = match &drawn {
                Drawn::Fence(mime, body) => crate::browser::body_key(mime, body),
                Drawn::Linked(_, key) => *key,
            };
            let open =
                matches!(&self.state.chat_page, Some((at, page)) if *at == pane && page.shows(key));
            let fresh = (!open).then(|| {
                let page = match drawn {
                    Drawn::Fence(mime, body) => NotebookPage::open(mime, &body, key),
                    Drawn::Linked(path, _) => crate::browser::picture_html(&path)
                        .and_then(|html| NotebookPage::open("text/html", &html, key)),
                };
                NotebookPage::of(page, key)
            });
            Some((pane, area, fresh))
        })();
        let Some((pane, area, fresh)) = due else {
            self.dirty |= self.state.chat_page.take().is_some();
            return;
        };
        if let Some(page) = fresh {
            self.state.chat_page = Some((pane, page));
            self.dirty = true;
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
            let page = NotebookPage::open(&mime, &body, key);
            self.state.notebook_page = Some((pane, NotebookPage::of(page, key)));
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
    Linked(std::path::PathBuf, u64),
}

#[derive(Default)]
pub(crate) struct LinkedCache {
    revision: Option<u64>,
    links: std::collections::BTreeMap<(usize, usize), Option<(std::path::PathBuf, u64)>>,
}

impl LinkedCache {
    fn observe(&mut self, (revision, _): (u64, u64)) {
        if self.revision != Some(revision) {
            self.links.clear();
            self.revision = Some(revision);
        }
    }

    fn linked(
        &mut self,
        chip: (usize, usize),
        cwd: &str,
        link: &str,
    ) -> Option<(std::path::PathBuf, u64)> {
        self.links
            .entry(chip)
            .or_insert_with(|| {
                let path = linked_page(cwd, link).ok()?;
                let modified = std::fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .ok();
                let key =
                    crate::browser::body_key("file", &format!("{}{modified:?}", path.display()));
                Some((path, key))
            })
            .clone()
    }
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
    use ratatui::layout::Rect;

    use super::*;

    #[test]
    fn linked_pages_are_rechecked_when_the_transcript_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-linked-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("picture.png"), b"image")?;
        let cwd = dir.to_string_lossy();
        let mut cache = super::LinkedCache::default();
        cache.observe((1, 0));
        let first = cache
            .linked((1, 0), &cwd, "picture.png")
            .ok_or("page missing")?;
        std::fs::remove_file(dir.join("picture.png"))?;
        assert_eq!(cache.linked((1, 0), &cwd, "picture.png"), Some(first));
        cache.observe((2, 0));
        assert_eq!(cache.linked((1, 0), &cwd, "picture.png"), None);
        std::fs::write(dir.join("picture.png"), b"new image")?;
        assert_eq!(cache.linked((1, 0), &cwd, "picture.png"), None);
        cache.observe((3, 0));
        assert!(cache.linked((1, 0), &cwd, "picture.png").is_some());
        assert!(cache.linked((2, 0), &cwd, "../picture.png").is_none());
        std::fs::remove_dir_all(dir)?;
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

    /// Dies with a page behind another tab drawing frames no one sees, or ended there, which once
    /// left a dead picture.
    #[test]
    fn a_page_no_pane_on_screen_shows_stops_drawing_and_lives_on()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-page-rest-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let (shim, log) = (dir.join("engine.sh"), dir.join("log"));
        let attached = concat!(
            r#"{"id":1,"result":{"targetId":"T"}}\000"#,
            r#"{"id":2,"result":{"sessionId":"S"}}\000"#
        );
        let script = format!(
            "#!/bin/sh\nprintf '{attached}'\nexec 3>&1\nexec cat > '{}'\n",
            log.display()
        );
        std::fs::write(&shim, script)?;
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&shim, mode)?;
        let engine = yi_browser::BrowserEngine::Chrome;
        let (url, size) = ("http://localhost:1/", (400, 200));
        let profile = dir.join("profile");
        let browser =
            yi_browser::Browser::launch(&shim, engine, &shim, None, &profile, url, size, 1)?;
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/r".to_owned(), theme);
        app.kitty = true;
        let pane = app.state.focused_pane_id().ok_or("no pane")?;
        let rect = Rect::new(0, 0, 40, 20);
        let page = BrowserPane::driven(browser, rect);
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = PaneContent::Browser(Box::new(page));
        }
        let draws = |log: &std::path::Path| {
            let told = std::fs::read_to_string(log).unwrap_or_default();
            let start = told.rfind("Page.startScreencast");
            start.map(|start| told.rfind("Page.stopScreencast") < Some(start))
        };
        for shown in [true, false, true] {
            app.hits = Some(crate::render::Hits {
                panes: shown.then_some((pane, rect)).into_iter().collect(),
                ..crate::render::Hits::default()
            });
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while draws(&log) != Some(shown) {
                if std::time::Instant::now() > until {
                    return Err(format!("shown {shown}, drawing {:?}", draws(&log)).into());
                }
                app.pump_browsers();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        drop(app);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a linked page that cannot be drawn read again, and the screen drawn again, on
    /// every pass of the loop.
    #[test]
    fn a_page_that_fails_to_open_is_tried_once() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-page-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let report = std::fs::File::create(dir.join("report.html"))?;
        report.set_len(8 * 1024 * 1024 + 1)?;
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let root = dir.display().to_string();
        let mut app = App::new(root, theme);
        let session = crate::model::SessionId("s-page".to_owned());
        let mut chat = app.make_chat(&session);
        let said = serde_json::from_value(serde_json::json!({
            "type": "message", "id": "a1", "parentId": null, "seq": 1, "timestamp": 1,
            "message": {"role": "assistant",
                "content": [{"type": "text", "text": "Written: ![the report](report.html)"}],
                "api": "faux", "provider": "faux", "model": "faux-1",
                "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                    "totalTokens": 0, "cost": {"input": 0, "output": 0, "cacheRead": 0,
                        "cacheWrite": 0, "total": 0}},
                "stopReason": "stop", "timestamp": 1}
        }))?;
        chat.app.apply(yi_tui::Reply::History(vec![said]));
        if let Some(focused) = app.state.focused_pane_mut() {
            focused.content = PaneContent::Session {
                session: Some(session),
                chat: Some(chat),
            };
        }
        app.state.zone = crate::model::Zone::Panes;
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40))?;
        let mut owners = std::collections::HashMap::new();
        for _ in 0..3 {
            crate::present(
                &mut app,
                &mut terminal,
                &theme,
                &mut owners,
                &mut Vec::new(),
            )?;
        }
        app.dirty = false;
        app.pump_chat_page();
        assert!(app.dirty, "the link was not looked at");
        app.dirty = false;
        app.pump_chat_page();
        assert!(!app.dirty, "the page that failed was opened again");
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
