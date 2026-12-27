//! The agent points at a file, a page or the notebook: the console opens it in front when the
//! user has been idle, else beside them with the keys left alone, and answers which it did.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use yi_types::acp::{
    AcpHandoffParams, AcpShowOutcome, AcpShowParams, AcpShowResult, AcpShowStrength,
};

use super::diffs::SideKind;
use super::{App, Outbound};
use crate::model::{PaneContent, SessionId};

/// The owner's rule for `front`: "Front only if you are idle there"; this long without input.
const IDLE: Duration = Duration::from_secs(10);

const REFUSED_KIND: &str = "The console shows files, pages (an http or https address, or an \
    html, svg, png or jpg file), the notebook (a kernel:// address) and a background command (a \
    job:// address); this address is none.";

#[derive(Debug, PartialEq)]
enum Shown {
    File(PathBuf, Option<usize>),
    Web(String),
    PageFile(PathBuf),
    Notebook,
    Job(u64),
}

/// A file and line (`yi://file/<path>#L<n>`, `<path>:<n>` or a path under `cwd`), a page, the notebook or a job.
fn target(address: &str, cwd: &str) -> Option<Shown> {
    let lower = address.to_ascii_lowercase();
    if ["http://", "https://"]
        .iter()
        .any(|web| lower.starts_with(web))
    {
        return Some(Shown::Web(address.to_owned()));
    }
    if lower.starts_with("kernel://") {
        return Some(Shown::Notebook);
    }
    if let Some(job) = address.strip_prefix("job://") {
        return job.trim_matches('/').parse().ok().map(Shown::Job);
    }
    let (path, line) = match address.strip_prefix("yi://") {
        Some(named) => {
            let file = named.strip_prefix("file/")?;
            let (path, line) = file.split_once("#L").unwrap_or((file, ""));
            (path, line.parse().ok())
        }
        None => match address.rsplit_once(':') {
            Some((path, line)) if !path.is_empty() && line.parse::<usize>().is_ok() => {
                (path, line.parse().ok())
            }
            _ => (address, None),
        },
    };
    let path = Path::new(cwd).join(path);
    let extension = path.extension().and_then(|ext| ext.to_str());
    let page = line.is_none() && extension.is_some_and(yi_tui::markdown::is_page_extension);
    Some(match page {
        true => Shown::PageFile(path),
        false => Shown::File(path, line),
    })
}
fn is_picture(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg"
    )
}

fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' | b'~' => {
                url.push(char::from(byte))
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

impl App {
    /// A key or the mouse came in: the user is at the console. A resize is the terminal's.
    pub(super) fn touched(&mut self, event: &ratatui::crossterm::event::Event) {
        use ratatui::crossterm::event::{
            Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind,
        };
        if !matches!(
            event,
            Event::Resize(..) | Event::FocusLost | Event::FocusGained
        ) {
            self.last_input = Some(self.clock.now());
        }
        let press = matches!(event, Event::Key(key) if key.kind != KeyEventKind::Release);
        if press {
            self.news.away = false;
        }
        // Invariant: a terminal sends a held key as presses, so what `l`, `B`, `0`, `p` and `u` ask
        // is answered by `y` alone; whatever else is pressed or pasted, anywhere, takes it back.
        let typed = match event {
            Event::Key(key) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => Some(key.code),
            _ => None,
        };
        let yes = typed == Some(KeyCode::Char('y'));
        let click =
            matches!(event, Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Down(_)));
        if press || click || matches!(event, Event::Paste(_)) {
            for diff in self.state.diffs.values_mut() {
                let armed = &mut diff.commit.armed;
                let owed = matches!(armed, Some(crate::commit::Armed::Owed(_)));
                let stays = if owed {
                    typed == Some(KeyCode::Char('p'))
                } else {
                    yes
                };
                self.dirty |= !stays && armed.take().is_some();
                diff.bring.armed &= yes;
                if !yes && diff.land_armed.take().is_some() {
                    diff.rev = diff.rev.saturating_add(1);
                    self.dirty = true;
                }
            }
            for pane in self.state.panes.values_mut() {
                if let PaneContent::Editor(editor) = &mut pane.content
                    && let Some(settling) = &mut editor.draft.settling
                {
                    settling.armed &= yes;
                }
            }
        }
    }

    /// A method the worker sent that is no update: a show is carried out and answered, and a
    /// request the console does not know is refused, where it used to go unanswered.
    pub(super) fn asked(&mut self, outbound: &Outbound, method: &str, value: &Value) {
        let params = value.get("params").cloned();
        let handoff = (method == yi_types::acp::HANDOFF_METHOD)
            .then(|| serde_json::from_value::<AcpHandoffParams>(params.clone()?).ok())
            .flatten();
        if let (Some(id), Some(handoff)) = (value.get("id"), handoff) {
            return self.hand_off(outbound, id, &handoff);
        }
        let show = (method == yi_types::acp::SHOW_METHOD)
            .then(|| serde_json::from_value::<AcpShowParams>(params?).ok())
            .flatten();
        match (value.get("id"), show) {
            (Some(id), Some(params)) => self.show(outbound, id, &params),
            (_, _) => {
                self.state.dropped_frames = self.state.dropped_frames.saturating_add(1);
                if let Some(id) = value.get("id") {
                    let error = json!({"code": -32601, "message": "Method not found"});
                    let _ = outbound.send(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
                }
            }
        }
    }

    /// Answers a worker's `_yi/show`, having done what the answer says.
    fn show(&mut self, outbound: &Outbound, request_id: &Value, params: &AcpShowParams) {
        let result = self.shown(params);
        let response = json!({"jsonrpc": "2.0", "id": request_id, "result": result});
        if !outbound.send(&response) {
            self.note("send failed: show answer not delivered");
        }
        self.dirty = true;
    }

    /// Whether the showing tab has a pane on `session`: a file of a session the user is not
    /// looking at does not arrive in the one they are.
    fn on_screen(&self, session: &SessionId) -> bool {
        let shown = self.state.tab().map(|tab| tab.layout.pane_ids());
        let panes = &self.state.panes;
        let on = |id: &crate::layout::PaneId| panes.get(id).and_then(|pane| pane.session());
        shown.is_some_and(|ids| ids.iter().any(|id| on(id) == Some(session)))
    }

    pub(super) fn shown(&mut self, params: &AcpShowParams) -> AcpShowResult {
        let refused = |note: &str| AcpShowResult {
            outcome: AcpShowOutcome::Refused,
            note: Some(note.to_owned()),
        };
        let session = SessionId(params.session_id.clone());
        if !self.on_screen(&session) {
            return refused("That session is not on screen.");
        }
        let Some(thing) = target(&params.address, &params.cwd) else {
            return refused(REFUSED_KIND);
        };
        let idle = self
            .last_input
            .is_none_or(|at| self.clock.since(at) >= IDLE);
        let front = params.strength == AcpShowStrength::Front && idle;
        let (zone, home) = (self.state.zone, self.state.focused_pane_id());
        if let Shown::File(path, _) | Shown::PageFile(path) = &thing
            && let Some(off) = self.show_off(path)
        {
            return refused(&off);
        }
        let (done, waits) = match thing {
            Shown::File(path, line) => {
                let Some(path) = path.to_str() else {
                    return refused("The file's name is not valid UTF-8.");
                };
                if let Err(error) = self.show_file(
                    path,
                    params.cwd.clone(),
                    line,
                    super::editor::Show {
                        quiet: !front,
                        session: Some(session.clone()),
                        ..Default::default()
                    },
                ) {
                    return refused(&error);
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                (format!("added {name} as a tab"), "it waits as a tab")
            }
            Shown::Web(url) => match self.show_page(url, front) {
                Ok(url) => (format!("opened {url} beside you"), "it opened beside them"),
                Err(error) => return refused(&error),
            },
            Shown::PageFile(path) => {
                if !path.is_file() {
                    return refused(&format!("No such file: {}.", path.display()));
                }
                if is_picture(&path) {
                    if !self.open_picture(&path) {
                        return refused("no room for a preview pane beside this one.");
                    }
                    (
                        format!("opened {} beside you", path.display()),
                        "it opened beside them",
                    )
                } else {
                    match self.show_page(file_url(&path), front) {
                        Ok(url) => (format!("opened {url} beside you"), "it opened beside them"),
                        Err(error) => return refused(&error),
                    }
                }
            }
            Shown::Notebook => {
                if let Err(error) = self.show_notebook(&session, front) {
                    return refused(&error);
                }
                (
                    "opened the notebook beside you".to_owned(),
                    "it opened beside them",
                )
            }
            Shown::Job(job) => {
                if let Err(error) = self.show_job(&session, job, front) {
                    return refused(&error);
                }
                (
                    format!("opened job {job} beside you"),
                    "it opened beside them",
                )
            }
        };
        if front {
            let outcome = AcpShowOutcome::Front;
            return AcpShowResult {
                outcome,
                note: None,
            };
        }
        if let (Some(home), Some(tab)) = (home, self.state.tab_mut()) {
            tab.layout.focus_pane(home);
        }
        self.state.zone = zone;
        self.flash = Some((format!("the agent {done}"), self.clock.now()));
        let note = match params.strength {
            AcpShowStrength::Front => Some(format!("The user is busy; {waits}.")),
            AcpShowStrength::Peek => Some(format!("The console has no peek; {waits}.")),
            AcpShowStrength::Tab | AcpShowStrength::Other(_) => None,
        };
        AcpShowResult {
            outcome: AcpShowOutcome::Tab,
            note,
        }
    }

    fn tab_pane(&self, wanted: impl Fn(&PaneContent) -> bool) -> Option<crate::layout::PaneId> {
        let ids = self.state.tab()?.layout.pane_ids();
        let panes = &self.state.panes;
        (ids.into_iter()).find(|id| panes.get(id).is_some_and(|pane| wanted(&pane.content)))
    }

    fn show_page(&mut self, url: String, front: bool) -> Result<String, String> {
        let open = self
            .tab_pane(|content| matches!(content, PaneContent::Browser(page) if page.url() == url));
        match open {
            Some(pane) if front => self.focus_pane(pane),
            Some(_) => {}
            None if self.open_pane(Ok(url.clone())) => {}
            None => return Err("There is no room for another pane.".to_owned()),
        }
        Ok(url)
    }

    pub(super) fn show_job(
        &mut self,
        session: &SessionId,
        job: u64,
        front: bool,
    ) -> Result<(), String> {
        let open = self.tab_pane(|content| {
            matches!(content, PaneContent::Terminal(pty)
                if pty.watching().is_some_and(|watch| watch.session == *session && watch.job == job))
        });
        match open {
            Some(pane) if front => self.focus_pane(pane),
            Some(_) => {}
            None => self.open_watch(session, job)?,
        }
        Ok(())
    }

    fn show_notebook(&mut self, session: &SessionId, front: bool) -> Result<(), String> {
        let notebook = |content: &PaneContent| matches!(content, PaneContent::Notebook { session: Some(bound), .. } if bound == session);
        let chat = |content: &PaneContent| matches!(content, PaneContent::Session { session: Some(bound), .. } if bound == session);
        let pane = match (self.tab_pane(notebook), self.tab_pane(chat)) {
            (Some(open), _) => open,
            (None, Some(chat)) => {
                let opened = self.open_side(chat, Some(session.clone()), SideKind::Notebook);
                self.state.side_opened.insert(session.clone());
                opened.ok_or("There is no room for another pane.")?
            }
            (None, None) => return Err("That session's chat is not on screen.".to_owned()),
        };
        if front {
            self.focus_pane(pane);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Instant;

    use yi_tui::colors::{ColorTier, Theme};

    use super::*;
    use crate::model::PaneContent;

    type TestResult = Result<(), Box<dyn Error>>;

    /// This crate's own folder: real files, written by nobody in the test.
    const HERE: &str = env!("CARGO_MANIFEST_DIR");

    /// A console whose one pane is on session `s1`, its clock held still.
    fn console() -> Result<App, Box<dyn Error>> {
        let mut app = App::new(HERE.to_owned(), Theme::new(ColorTier::TrueColor, true));
        app.clock = yi_tui::motion::Clock::Fixed(Instant::now());
        app.state.zone = crate::model::Zone::Panes;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Notebook {
            session: Some(SessionId("s1".to_owned())),
            full: false,
            drawn: None,
        };
        Ok(app)
    }

    fn ask(address: &str, strength: AcpShowStrength) -> AcpShowParams {
        AcpShowParams {
            session_id: "s1".to_owned(),
            address: address.to_owned(),
            cwd: HERE.to_owned(),
            strength,
        }
    }

    /// The file each editor tab of the focused pane's panel shows, the one in front first,
    /// with its cursor's row.
    fn front(app: &App) -> Option<(String, usize)> {
        let panes = app.state.panes.values();
        let tabs = panes.filter_map(|pane| match &pane.content {
            PaneContent::Editor(tabs) => Some(tabs),
            _ => None,
        });
        let shown = tabs
            .map(|tabs| tabs.files().nth(tabs.shown_index()))
            .next()??;
        let name = shown.path.rsplit('/').next().unwrap_or_default().to_owned();
        Some((name, shown.text.cursor().0))
    }

    /// The owner's rule: "Front only if you are idle there". Idle, the file comes forward with
    /// the keys, on its line; ten seconds short of that it waits as a tab and says so.
    #[test]
    fn front_comes_forward_only_when_the_user_is_idle() -> TestResult {
        let mut app = console()?;
        let first = app.shown(&ask("Cargo.toml:2", AcpShowStrength::Front));
        assert_eq!((first.outcome, first.note), (AcpShowOutcome::Front, None));
        assert_eq!(front(&app), Some(("Cargo.toml".to_owned(), 1)), "on line 2");
        let editor = app.state.focused_pane_id();
        assert!(app.flash.is_none(), "in front needs no notice");
        app.last_input = Some(app.clock.now());
        app.clock.advance(IDLE - Duration::from_millis(1));
        let busy = app.shown(&ask("src/lib.rs:5", AcpShowStrength::Front));
        assert_eq!(busy.outcome, AcpShowOutcome::Tab);
        assert_eq!(
            busy.note.as_deref(),
            Some("The user is busy; it waits as a tab.")
        );
        assert_eq!(
            front(&app),
            Some(("Cargo.toml".to_owned(), 1)),
            "what was in front stays"
        );
        assert_eq!(app.state.focused_pane_id(), editor, "and the keys");
        let said = app.flash.as_ref().map(|(text, _)| text.as_str());
        assert_eq!(said, Some("the agent added lib.rs as a tab"));
        app.clock.advance(Duration::from_millis(1));
        let idle = app.shown(&ask("src/lib.rs:5", AcpShowStrength::Front));
        assert_eq!(idle.outcome, AcpShowOutcome::Front);
        assert_eq!(front(&app), Some(("lib.rs".to_owned(), 4)));
        Ok(())
    }

    /// `tab` and `peek` never interrupt, idle or not: with no editor open the file gets a
    /// split of its own and the keys stay where they were.
    #[test]
    fn a_tab_or_a_peek_never_takes_the_keys() -> TestResult {
        for strength in [AcpShowStrength::Tab, AcpShowStrength::Peek] {
            let mut app = console()?;
            let (home, before) = (app.state.focused_pane_id(), app.state.panes.len());
            let answer = app.shown(&ask("Cargo.toml", strength.clone()));
            assert_eq!(answer.outcome, AcpShowOutcome::Tab, "{strength:?}");
            assert_eq!(app.state.focused_pane_id(), home, "{strength:?}");
            assert_eq!(app.state.panes.len(), before + 1, "a split of its own");
            assert_eq!(front(&app), Some(("Cargo.toml".to_owned(), 0)));
            let peeked = strength == AcpShowStrength::Peek;
            assert_eq!(answer.note.is_some(), peeked, "a peek says it became a tab");
        }
        Ok(())
    }

    /// What the console cannot show it refuses, saying why, and opens nothing.
    #[test]
    fn what_cannot_be_shown_is_refused_and_says_why() -> TestResult {
        let mut app = console()?;
        let panes = app.state.panes.len();
        let agent = app.shown(&ask("yi://agent/a/one", AcpShowStrength::Tab));
        assert_eq!(agent.outcome, AcpShowOutcome::Refused);
        assert_eq!(agent.note.as_deref(), Some(REFUSED_KIND));
        let missing = app.shown(&ask("no/such/file.rs:3", AcpShowStrength::Front));
        assert_eq!(missing.outcome, AcpShowOutcome::Refused);
        assert!(
            missing
                .note
                .is_some_and(|note| note.contains("no/such/file.rs"))
        );
        let mut other = ask("Cargo.toml", AcpShowStrength::Front);
        other.session_id = "s2".to_owned();
        let hidden = app.shown(&other);
        assert_eq!(hidden.outcome, AcpShowOutcome::Refused);
        assert_eq!(
            hidden.note.as_deref(),
            Some("That session is not on screen.")
        );
        assert_eq!(app.state.panes.len(), panes, "nothing opened");
        Ok(())
    }

    /// The three ways a model names a file, and a path that is already whole.
    #[test]
    fn an_address_names_a_file_a_page_or_the_notebook() {
        let at = |address| target(address, "/repo");
        let file = |path: &str, line| Some(Shown::File(PathBuf::from(path), line));
        let web = |url: &str| Some(Shown::Web(url.to_owned()));
        let page_file = |path: &str| Some(Shown::PageFile(PathBuf::from(path)));
        assert_eq!(at("src/a.rs"), file("/repo/src/a.rs", None));
        assert_eq!(at("src/a.rs:7"), file("/repo/src/a.rs", Some(7)));
        assert_eq!(at("yi://file/src/a.rs#L7"), file("/repo/src/a.rs", Some(7)));
        assert_eq!(at("yi://file/src/a.rs"), file("/repo/src/a.rs", None));
        assert_eq!(at("/abs/b.rs:2"), file("/abs/b.rs", Some(2)));
        assert_eq!(at("notes: draft.md"), file("/repo/notes: draft.md", None));
        assert_eq!(
            at("https://example.com/a?b=1"),
            web("https://example.com/a?b=1")
        );
        assert_eq!(at("HTTPS://example.com/"), web("HTTPS://example.com/"));
        assert_eq!(at("http://localhost:5173"), web("http://localhost:5173"));
        assert_eq!(at("out/chart.SVG"), page_file("/repo/out/chart.SVG"));
        assert_eq!(at("/abs/shot.jpeg"), page_file("/abs/shot.jpeg"));
        assert_eq!(
            at("yi://file/site/index.html"),
            page_file("/repo/site/index.html")
        );
        assert_eq!(
            at("yi://file/site/index.html#L40"),
            file("/repo/site/index.html", Some(40))
        );
        assert_eq!(
            at("site/index.html:12"),
            file("/repo/site/index.html", Some(12))
        );
        assert_eq!(at("out/shot.gif"), file("/repo/out/shot.gif", None));
        assert_eq!(at("out/shot.gif"), file("/repo/out/shot.gif", None));
        assert_eq!(at("kernel://self/df"), Some(Shown::Notebook));
        assert_eq!(at("KERNEL://self/df"), Some(Shown::Notebook));
        assert_eq!(at("yi://thread/t1"), None);
    }

    fn pages(app: &App) -> Vec<String> {
        let panes = app.state.panes.values();
        (panes.filter_map(|pane| match &pane.content {
            PaneContent::Browser(page) => Some(page.url().to_owned()),
            _ => None,
        }))
        .collect()
    }

    #[test]
    fn a_page_opens_beside_the_user_once_and_comes_forward_only_when_idle() -> TestResult {
        let mut app = console()?;
        let url = "https://example.com/";
        app.last_input = Some(app.clock.now());
        let (home, zone) = (app.state.focused_pane_id(), app.state.zone);
        let busy = app.shown(&ask(url, AcpShowStrength::Front));
        assert_eq!(busy.outcome, AcpShowOutcome::Tab);
        assert_eq!(
            busy.note.as_deref(),
            Some("The user is busy; it opened beside them.")
        );
        assert_eq!(pages(&app), [url]);
        assert_eq!((app.state.focused_pane_id(), app.state.zone), (home, zone));
        let said = app.flash.as_ref().map(|(text, _)| text.as_str());
        assert_eq!(
            said,
            Some("the agent opened https://example.com/ beside you")
        );
        let again = app.shown(&ask(url, AcpShowStrength::Tab));
        assert_eq!((again.outcome, pages(&app).len()), (AcpShowOutcome::Tab, 1));
        app.clock.advance(IDLE);
        let idle = app.shown(&ask(url, AcpShowStrength::Front));
        assert_eq!(
            (idle.outcome, pages(&app).len()),
            (AcpShowOutcome::Front, 1)
        );
        let focused = app
            .state
            .focused_pane_id()
            .and_then(|id| app.state.panes.get(&id));
        assert!(matches!(
            focused.map(|pane| &pane.content),
            Some(PaneContent::Browser(_))
        ));
        Ok(())
    }

    #[test]
    fn a_page_file_opens_as_a_page_and_a_missing_one_is_refused() -> TestResult {
        let dir = std::env::temp_dir().join(format!("yi-show-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let chart = dir.join("chart.svg");
        std::fs::write(&chart, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")?;
        let mut app = console()?;
        let shown = app.shown(&ask(&chart.to_string_lossy(), AcpShowStrength::Tab));
        assert_eq!(shown.outcome, AcpShowOutcome::Tab);
        assert_eq!(pages(&app), [format!("file://{}", chart.display())]);
        let gone = dir.join("gone.png");
        let missing = app.shown(&ask(&gone.to_string_lossy(), AcpShowStrength::Tab));
        assert_eq!(missing.outcome, AcpShowOutcome::Refused);
        assert!(missing.note.is_some_and(|note| note.contains("gone.png")));
        assert_eq!(pages(&app).len(), 1, "nothing more opened");
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn a_kernel_address_opens_the_notebook_beside_the_chat() -> TestResult {
        let mut app = console()?;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(SessionId("s1".to_owned())),
            chat: None,
        };
        let notebooks = |app: &App| {
            (app.state.panes.values())
                .filter(|pane| matches!(pane.content, PaneContent::Notebook { .. }))
                .count()
        };
        let shown = app.shown(&ask("kernel://self/df", AcpShowStrength::Tab));
        assert_eq!((shown.outcome, notebooks(&app)), (AcpShowOutcome::Tab, 1));
        assert_eq!(app.state.focused_pane_id(), Some(home));
        let again = app.shown(&ask("kernel://self", AcpShowStrength::Tab));
        assert_eq!((again.outcome, notebooks(&app)), (AcpShowOutcome::Tab, 1));
        Ok(())
    }

    #[test]
    fn a_kernel_address_comes_forward_to_the_notebook_when_the_user_is_idle() -> TestResult {
        let mut app = console()?;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(SessionId("s1".to_owned())),
            chat: None,
        };
        app.last_input = None;
        let shown = app.shown(&ask("kernel://self/df", AcpShowStrength::Front));
        assert_eq!(shown.outcome, AcpShowOutcome::Front);
        let focused = app
            .state
            .focused_pane_id()
            .and_then(|id| app.state.panes.get(&id));
        assert!(matches!(
            focused.map(|pane| &pane.content),
            Some(PaneContent::Notebook { .. })
        ));
        Ok(())
    }

    #[test]
    fn a_kernel_address_comes_forward_to_an_open_notebook_when_the_user_is_idle() -> TestResult {
        let mut app = console()?;
        let home = app.state.focused_pane_id().ok_or("a pane")?;
        let pane = app.state.panes.get_mut(&home).ok_or("the pane")?;
        pane.content = PaneContent::Session {
            session: Some(SessionId("s1".to_owned())),
            chat: None,
        };
        let opened = app.shown(&ask("kernel://self/df", AcpShowStrength::Tab));
        assert_eq!(opened.outcome, AcpShowOutcome::Tab);
        assert_eq!(
            app.state.focused_pane_id(),
            Some(home),
            "the chat keeps the keys"
        );
        app.last_input = Some(app.clock.now());
        app.clock.advance(IDLE);
        let shown = app.shown(&ask("kernel://self/df", AcpShowStrength::Front));
        assert_eq!(shown.outcome, AcpShowOutcome::Front);
        let focused = app
            .state
            .focused_pane_id()
            .and_then(|id| app.state.panes.get(&id));
        assert!(matches!(
            focused.map(|pane| &pane.content),
            Some(PaneContent::Notebook { .. })
        ));
        Ok(())
    }

    #[test]
    fn a_page_file_whose_name_has_reserved_characters_opens_at_its_own_address() -> TestResult {
        let dir = std::env::temp_dir().join(format!("yi-show-hash-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let chart = dir.join("chart#2 100%.svg");
        std::fs::write(&chart, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")?;
        let mut app = console()?;
        let shown = app.shown(&ask(&chart.to_string_lossy(), AcpShowStrength::Tab));
        let url = format!("file://{}/chart%232%20100%25.svg", dir.display());
        assert_eq!(
            (shown.outcome, pages(&app)),
            (AcpShowOutcome::Tab, vec![url])
        );
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a file the second chat's agent points at asked about through the chat in use,
    /// whose folder holds it too.
    #[test]
    fn a_file_an_agent_points_at_is_its_own_chats() -> TestResult {
        for strength in [AcpShowStrength::Front, AcpShowStrength::Tab] {
            let (mut app, [first, _]) =
                super::super::editor::tests::two_chats(Path::new(HERE), "")?;
            app.focus_pane(first);
            let mut shows = ask("src/lib.rs", strength.clone());
            shows.session_id = "s-b".to_owned();
            assert_ne!(app.shown(&shows).outcome, AcpShowOutcome::Refused);
            let mut files = app
                .state
                .panes
                .values()
                .filter_map(|pane| match &pane.content {
                    PaneContent::Editor(tabs) => tabs.files().next(),
                    _ => None,
                });
            let asks = files.next().and_then(|file| file.draft.session.clone());
            assert_eq!(asks, Some(SessionId("s-b".to_owned())), "{strength:?}");
        }
        Ok(())
    }
}
