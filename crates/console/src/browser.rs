//! The browser pane: a one-row URL bar over a headless Chrome page whose screencast PNGs ride
//! the kitty graphics protocol undecoded, and the mapping of terminal input onto CDP input.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;
use yi_browser::{Browser, BrowserEngine, Update};
use yi_tui::colors::Theme;
use yi_types::cdp::{KeyInput, MouseButton, MouseInput, MouseKind as CdpMouse};

use crate::app::{App, MouseKind};
use crate::layout::PaneId;
use crate::model::PaneContent;

/// Invariant: frame ids start far above every other owner in [`crate::app::ids`]'s map, so
/// none can reach one (#806).
const FRAME_ID_BASE: u32 = 0x00F0_0000;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const BAR: &str = "‹ › ↻ ";
const MAX_LINKED_PAGE_BYTES: u64 = 8 * 1024 * 1024;

pub enum Engine {
    Idle,
    /// The `[…]` row shown while the engine's pin installs.
    Installing(String),
    Live(Box<Browser>),
    Failed(String),
}

/// Where the chosen engine's pin goes, from the composition root: the plugin table is not the
/// console's to read.
#[derive(Debug, Clone)]
pub struct Pinned {
    pub program: PathBuf,
    pub version: String,
    pub dir: PathBuf,
}

/// The console's one source of a page engine: the choice, the configured path, the pin, and
/// the one install of it every browser pane waits on.
#[derive(Default)]
pub struct Chrome {
    engine: BrowserEngine,
    configured: Option<PathBuf>,
    pinned: Option<Pinned>,
    installer: Option<PathBuf>,
    install: Install,
}

#[derive(Default)]
enum Install {
    #[default]
    Idle,
    Running(Receiver<Result<(), String>>),
    Done(Result<(), String>),
}

impl Chrome {
    pub fn new(engine: BrowserEngine, configured: Option<PathBuf>, pinned: Option<Pinned>) -> Self {
        Self {
            engine,
            configured,
            pinned,
            installer: std::env::current_exe().ok(),
            install: Install::Idle,
        }
    }

    /// No engine found: a configured path or a target with no pin is a row naming the fix;
    /// otherwise the pane waits on the install, started here unless one is running.
    fn missing(&mut self, looked: &[String]) -> Engine {
        let words = yi_browser::install_words(self.engine).join(" ");
        let pinned = self.pinned.as_ref().filter(|_| self.configured.is_none());
        let Some(pinned) = pinned else {
            let what = match self.engine {
                BrowserEngine::Chrome => "no Chrome or Chromium found",
                BrowserEngine::Moli => "no Moli found",
            };
            return Engine::Failed(format!(
                "{what} · looked in {} · install one, or set browser.path in ~/.yi/config.json",
                looked.join(", ")
            ));
        };
        if matches!(self.install, Install::Done(Ok(()))) {
            return Engine::Failed(format!(
                "`yi {words}` finished, yet {} is not there",
                pinned.program.display()
            ));
        }
        let what = match self.engine {
            BrowserEngine::Chrome => "chrome-headless-shell",
            BrowserEngine::Moli => "moli",
        };
        let size = match self.engine {
            BrowserEngine::Chrome => "~100 MB",
            BrowserEngine::Moli => "~45 MB",
        };
        let row = format!(
            "[installing {what} {} ({size}) with `yi {words}` · {}]",
            pinned.version,
            pinned.dir.display()
        );
        if !matches!(self.install, Install::Running(_)) {
            self.install = Install::Running(spawn_install(self.installer.clone(), self.engine));
        }
        Engine::Installing(row)
    }

    fn installed(&mut self) -> Option<Result<(), String>> {
        if let Install::Running(outcome) = &self.install {
            match outcome.try_recv() {
                Ok(done) => self.install = Install::Done(done),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.install = Install::Done(Err("the install stopped without a word".into()));
                }
            }
        }
        match &self.install {
            Install::Done(done) => Some(done.clone()),
            Install::Idle | Install::Running(_) => Some(Ok(())),
        }
    }
}

/// Runs [`yi_browser::add_pinned`] off the frame loop.
fn spawn_install(yi: Option<PathBuf>, engine: BrowserEngine) -> Receiver<Result<(), String>> {
    let (done, outcome) = std::sync::mpsc::sync_channel(1);
    let refused = done.clone();
    let installing = std::thread::Builder::new().spawn(move || {
        let result = match yi {
            Some(yi) => yi_browser::add_pinned(&yi, engine).map(drop),
            None => Err("couldn't find the running yi to install the page engine with".into()),
        };
        let _ = done.send(result);
    });
    if let Err(error) = installing {
        let _ = refused.try_send(Err(error.to_string()));
    }
    outcome
}

/// A notebook's newest html or svg display: its body served from a folder of its own and run
/// by the page engine, whose frames take the place the newest plot takes.
pub struct NotebookPage {
    body: u64,
    /// None for a page that could not be made: it is remembered, so no pass tries it again.
    origin: Option<yi_browser::Origin>,
    pane: BrowserPane,
}

pub fn picture_html(path: &std::path::Path) -> std::io::Result<String> {
    let file = std::fs::File::open(path)?;
    let too_large = || {
        std::io::Error::other(format!(
            "linked page exceeds {MAX_LINKED_PAGE_BYTES} bytes (8 MiB); press its view chip to open it in a browser pane"
        ))
    };
    let mut bytes = Vec::new();
    file.take(MAX_LINKED_PAGE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_LINKED_PAGE_BYTES {
        return Err(too_large());
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "html" {
        return String::from_utf8(bytes).map_err(std::io::Error::other);
    }
    let mime = yi_browser::mime(&path.with_extension(&extension));
    let data = yi_types::encoding::base64(&bytes);
    Ok(yi_browser::picture_page(mime, &data))
}

/// A body's identity, so a redraw of the same display keeps its page.
#[must_use]
pub fn body_key(mime: &str, body: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (mime, body).hash(&mut hasher);
    hasher.finish()
}

impl NotebookPage {
    /// The page for `body`, known by `key`, which the caller derives once per display.
    pub fn open(mime: &str, body: &str, key: u64) -> std::io::Result<Self> {
        let origin = yi_browser::Origin::page(&yi_browser::page_html(mime, body))?;
        let mut pane = BrowserPane::new(Some(origin.url()));
        pane.editing = None;
        Ok(Self {
            body: key,
            origin: Some(origin),
            pane,
        })
    }

    pub fn of(page: std::io::Result<Self>, key: u64) -> Self {
        page.unwrap_or_else(|why| {
            let mut pane = BrowserPane::new(None);
            pane.fail(why.to_string());
            Self {
                body: key,
                origin: None,
                pane,
            }
        })
    }

    #[must_use]
    pub fn shows(&self, key: u64) -> bool {
        self.body == key
    }

    /// Sizes the page to `area` and drains the engine; true when a redraw is due.
    pub fn pump(&mut self, area: Rect, cell: (usize, usize), chrome: &mut Chrome) -> bool {
        if self.origin.is_none() {
            return false;
        }
        self.pane.page = area;
        self.pane.pump(true, cell, chrome)
    }

    /// A press inside the page, and the drag and release it began; a press elsewhere is not its.
    pub fn mouse(&mut self, kind: MouseKind, x: u16, y: u16, cell: (usize, usize)) -> bool {
        if !self.pane.page.contains(Position { x, y }) && !self.pane.pressed {
            return false;
        }
        self.pane.mouse(kind, x, y, cell)
    }

    #[must_use]
    pub fn area(&self) -> Rect {
        self.pane.page
    }

    #[must_use]
    pub fn frame(&self) -> Option<(u64, &str)> {
        self.pane
            .frame
            .as_ref()
            .map(|(seq, png)| (*seq, png.as_str()))
    }
}

pub struct BrowserPane {
    url: String,
    editing: Option<String>,
    engine: Engine,
    frame: Option<(u64, String)>,
    notice: Option<String>,
    page: Rect,
    size: (u32, u32),
    scale: u32,
    clicks: Clicks,
    pressed: bool,
    /// No one sees the page, so it draws nothing; it lives on, and its last frame stays.
    resting: bool,
    /// A picture pane: its own bytes sit in the frame, with no page engine to fail to paint it.
    still: bool,
    /// The still picture's pixel size, so its placement fits the pane keeping its aspect ratio.
    dims: Option<(u32, u32)>,
}

impl BrowserPane {
    /// With no URL the bar opens for typing one.
    pub fn new(url: Option<String>) -> Self {
        Self {
            editing: url.is_none().then(String::new),
            url: url.unwrap_or_else(|| "about:blank".to_owned()),
            engine: Engine::Idle,
            frame: None,
            still: false,
            dims: None,
            notice: None,
            page: Rect::default(),
            size: (0, 0),
            scale: 1,
            clicks: Clicks::default(),
            pressed: false,
            resting: false,
        }
    }
    pub fn view(
        &mut self,
        inner: Rect,
        kitty: bool,
        theme: &Theme,
    ) -> (String, Vec<Line<'static>>) {
        self.page = Rect {
            y: inner.y.saturating_add(1),
            height: inner.height.saturating_sub(1),
            ..inner
        };
        let bar = match &self.editing {
            Some(text) => Line::styled(format!("{BAR}{text}▏"), theme.accent_style()),
            None => Line::styled(format!("{BAR}{}", self.url), theme.dim_style()),
        };
        let status = match (&self.engine, kitty, &self.frame) {
            (Engine::Failed(why), ..) => Some(format!("[browser: {why}]")),
            (Engine::Installing(row), ..) => Some(row.clone()),
            (_, false, _) => Some(
                "[page not drawn: this terminal does not speak the kitty graphics protocol · \
                 open the console in Ghostty or kitty]"
                    .to_owned(),
            ),
            (_, true, _) if self.notice.is_some() => self.notice.clone(),
            (_, true, None) => Some("loading…".to_owned()),
            (_, true, Some(_)) => None,
        };
        let mut lines = vec![bar];
        let width = usize::from(inner.width);
        for row in status.iter().flat_map(|text| wrap(text, width)) {
            lines.push(Line::styled(row, theme.dim_style()));
        }
        let host = yi_types::url::url_authority(&self.url).unwrap_or(self.url.as_str());
        (
            format!("◎ {}", host.chars().take(24).collect::<String>()),
            lines,
        )
    }

    pub fn picture(path: &std::path::Path) -> Self {
        let mut pane = Self::new(None);
        pane.editing = None;
        pane.url = path.display().to_string();
        match std::fs::read(path) {
            Ok(bytes) => {
                let data = yi_types::encoding::base64(&bytes);
                let extension = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let mime = yi_browser::mime(&path.with_extension(&extension));
                pane.dims = yi_types::image::image_side(mime, &bytes);
                pane.frame = Some((1, data));
                pane.still = true;
            }
            Err(error) => pane.fail(error.to_string()),
        }
        pane
    }

    pub fn rest(&mut self) {
        if self.resting {
            return;
        }
        if let Some(browser) = self.live() {
            browser.router.freeze();
            let updates = browser.poll();
            self.resting = true;
            self.absorb(updates);
        }
    }

    /// Starts Chrome once the page has a size, follows it, and drains its updates; true when
    /// the pane needs a redraw.
    pub fn pump(&mut self, kitty: bool, cell: (usize, usize), chrome: &mut Chrome) -> bool {
        if self.still || !kitty || self.page.width == 0 || self.page.height == 0 {
            return false;
        }
        let scale = device_scale(cell);
        let size = css_size(self.page, css_cell(cell));
        match &mut self.engine {
            Engine::Failed(_) => false,
            Engine::Installing(_) => match chrome.installed() {
                None => false,
                Some(Ok(())) => {
                    self.engine = Engine::Idle;
                    true
                }
                Some(Err(why)) => {
                    self.engine = Engine::Failed(why);
                    true
                }
            },
            Engine::Idle => {
                (self.size, self.scale) = (size, scale);
                self.engine = launch(chrome, &self.url, size, scale);
                true
            }
            Engine::Live(browser) => {
                if std::mem::take(&mut self.resting) {
                    browser.router.thaw();
                }
                if (size, scale) != (self.size, self.scale) {
                    (self.size, self.scale) = (size, scale);
                    browser.router.resize(size, scale);
                }
                let updates = browser.poll();
                let dirty = !updates.is_empty();
                self.absorb(updates);
                dirty
            }
        }
    }

    fn absorb(&mut self, updates: Vec<Update>) {
        let mut frames = Vec::new();
        for update in updates {
            match update {
                Update::Frame(png) => frames.push(png),
                Update::Url(url) => {
                    self.url = url;
                    self.notice = None;
                }
                Update::NavigateFailed(why) => {
                    self.notice = Some(format!("[couldn't open the page: {why}]"));
                }
                Update::Skipped(why) => {
                    self.notice = Some(format!("[skipped a frame from Chrome: {why}]"));
                }
                Update::PageError(why) => {
                    self.notice = Some(format!("[the page's script failed: {why}]"));
                }
                Update::Answer(..) => {}
                Update::Failed(why) => self.engine = Engine::Failed(why),
            }
        }
        // Only the newest frame is shown, so only it is scanned; an older one stands in only
        // when the newest is refused.
        if let Some(png) = frames
            .into_iter()
            .rev()
            .find(|png| yi_types::image::is_strict_base64(png))
        {
            let seq = self
                .frame
                .as_ref()
                .map_or(0, |(seq, _)| seq.wrapping_add(1));
            self.frame = Some((seq, png));
        }
    }

    fn live(&mut self) -> Option<&mut Browser> {
        match &mut self.engine {
            Engine::Live(browser) => Some(browser),
            Engine::Idle | Engine::Installing(_) | Engine::Failed(_) => None,
        }
    }

    /// Keys the page or the bar takes; ⌘, ⌥, ctrl+b and ctrl+c stay the console's.
    pub fn key(&mut self, key: &KeyEvent) -> bool {
        let reserved = KeyModifiers::ALT | KeyModifiers::SUPER;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.modifiers.intersects(reserved)
            || (ctrl && matches!(key.code, KeyCode::Char('b' | 'c')))
        {
            return false;
        }
        if ctrl && key.code == KeyCode::Char('l') {
            self.editing = Some(self.url.clone());
            return true;
        }
        let Some(text) = &mut self.editing else {
            for input in key_inputs(key) {
                if let Some(browser) = self.live() {
                    browser.router.key(&input);
                }
            }
            return true;
        };
        match key.code {
            KeyCode::Char(c) => text.push(c),
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Esc => self.editing = None,
            KeyCode::Enter => {
                let url = typed_url(text);
                self.editing = None;
                self.url.clone_from(&url);
                if let Some(browser) = self.live() {
                    browser.navigate(&url);
                }
            }
            _ => {}
        }
        true
    }

    pub fn paste(&mut self, text: &str) {
        match &mut self.editing {
            Some(bar) => bar.push_str(text),
            None => {
                if let Some(browser) = self.live() {
                    browser.router.insert_text(text);
                }
            }
        }
    }

    /// Shows `why` in place of a page that will never load.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn fail(&mut self, why: String) {
        self.editing = None;
        self.engine = Engine::Failed(why);
    }

    /// A press landed on the page and its release has not: the page owns the drag until then.
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// A mouse event at a cell of this pane: the bar's three marks and its text, or the page.
    pub fn mouse(&mut self, kind: MouseKind, x: u16, y: u16, cell: (usize, usize)) -> bool {
        let cell = css_cell(cell);
        let on_bar =
            y.checked_add(1) == Some(self.page.y) && (self.page.x..self.page.right()).contains(&x);
        if on_bar && kind == MouseKind::Down {
            let column = x.saturating_sub(self.page.x);
            match (column / 2, self.live()) {
                (0, Some(browser)) => browser.router.go(-1),
                (1, Some(browser)) => browser.router.go(1),
                (2, Some(browser)) => browser.router.reload(),
                _ => self.editing = Some(self.url.clone()),
            }
            return true;
        }
        let held = matches!(kind, MouseKind::Drag | MouseKind::Up);
        if held && !self.pressed {
            return false;
        }
        let (x, y) = match held {
            true => (
                x.clamp(
                    self.page.x,
                    self.page.right().saturating_sub(1).max(self.page.x),
                ),
                y.clamp(
                    self.page.y,
                    self.page.bottom().saturating_sub(1).max(self.page.y),
                ),
            ),
            false => (x, y),
        };
        let Some(point) = css_point(self.page, cell, x, y) else {
            return false;
        };
        let input = match kind {
            MouseKind::Down => {
                self.pressed = true;
                let count = self.clicks.press((x, y), Instant::now());
                button(CdpMouse::MousePressed, point, count, 1)
            }
            MouseKind::Up => {
                self.pressed = false;
                button(CdpMouse::MouseReleased, point, self.clicks.count, 0)
            }
            MouseKind::Drag => button(CdpMouse::MouseMoved, point, 0, 1),
            MouseKind::Moved => MouseInput {
                button: MouseButton::None,
                ..button(CdpMouse::MouseMoved, point, 0, 0)
            },
            MouseKind::ScrollUp | MouseKind::ScrollDown => wheel(kind, point, cell),
            MouseKind::RightDown => return false,
        };
        if let Some(browser) = self.live() {
            browser.router.mouse(&input);
        }
        true
    }

    /// Incident: an overlay took the release of a press the page still held, so the pane kept
    /// the drag and ate every later one until a fresh click landed on it.
    pub fn release(&mut self, cell: (usize, usize)) {
        if !self.pressed {
            return;
        }
        let cell = css_cell(cell);
        self.pressed = false;
        let count = self.clicks.count;
        let Some(((x, y), _)) = self.clicks.last else {
            return;
        };
        let Some(point) = css_point(self.page, cell, x, y) else {
            return;
        };
        let Some(browser) = self.live() else {
            return;
        };
        browser
            .router
            .mouse(&button(CdpMouse::MouseReleased, point, count, 0));
    }
}
fn launch(chrome: &mut Chrome, url: &str, size: (u32, u32), scale: u32) -> Engine {
    let engine = chrome.engine;
    let pinned = chrome
        .pinned
        .as_ref()
        .map(|pinned| pinned.program.as_path());
    let program = match yi_browser::find(engine, chrome.configured.as_deref(), pinned) {
        Ok(found) => found,
        Err(looked) => return chrome.missing(&looked),
    };
    let launched = std::env::current_exe().and_then(|yi| {
        Browser::launch(
            &yi,
            engine,
            &program,
            pinned,
            &yi_browser::profile_dir(),
            url,
            size,
            scale,
        )
    });
    match launched {
        Ok(browser) => Engine::Live(Box::new(browser)),
        Err(error) => Engine::Failed(format!("{}: {error}", program.display())),
    }
}

/// A bare host gets `http://`, the scheme a local dev server speaks.
fn typed_url(text: &str) -> String {
    let text = text.trim();
    if text.contains("://") || text.starts_with("about:") {
        text.to_owned()
    } else {
        format!("http://{text}")
    }
}

/// The last `http://localhost:*` or `http://127.0.0.1:*` URL in a transcript, as printed; the
/// host is read from the authority, so userinfo cannot move the page off this machine.
pub fn last_local_url<'a>(sources: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut last = None;
    for source in sources {
        for word in source.split(|c: char| c.is_whitespace() || "<>()[]`'\"".contains(c)) {
            let word = word.trim_end_matches(['.', ',', ';']);
            let probe = word.trim_end_matches('\\');
            let local =
                yi_types::url::http_loopback_host_and_port(probe).is_some_and(|(_, port)| {
                    port.is_some_and(|port| {
                        !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
                    })
                });
            if local {
                last = Some(word.to_owned());
            }
        }
    }
    last
}

pub use yi_tui::chrome::device_scale;

/// A cell in CSS pixels: the terminal's backing pixels over [`device_scale`].
pub fn css_cell(cell: (usize, usize)) -> (usize, usize) {
    let scale = usize::try_from(device_scale(cell)).unwrap_or(1);
    (cell.0 / scale, cell.1 / scale)
}

pub fn css_size(page: Rect, (width, height): (usize, usize)) -> (u32, u32) {
    let px = |cells: u16, cell: usize| {
        u32::try_from(usize::from(cells).saturating_mul(cell)).unwrap_or(u32::MAX)
    };
    (px(page.width, width), px(page.height, height))
}

/// The centre of cell (x, y) in CSS pixels from the page's corner; `None` off the page.
pub fn css_point(
    page: Rect,
    (width, height): (usize, usize),
    x: u16,
    y: u16,
) -> Option<(u32, u32)> {
    if !page.contains(Position::new(x, y)) {
        return None;
    }
    let at = |offset: u16, cell: usize| {
        let px = usize::from(offset)
            .saturating_mul(cell)
            .saturating_add(cell / 2);
        u32::try_from(px).unwrap_or(u32::MAX)
    };
    Some((
        at(x.saturating_sub(page.x), width),
        at(y.saturating_sub(page.y), height),
    ))
}

fn button(kind: CdpMouse, (x, y): (u32, u32), click_count: u8, buttons: u8) -> MouseInput {
    MouseInput {
        kind,
        x,
        y,
        button: MouseButton::Left,
        buttons,
        click_count,
        delta_x: 0,
        delta_y: 0,
        modifiers: 0,
    }
}

/// One notch scrolls three rows of the terminal's own cell height, as a chat pane does.
pub fn wheel(kind: MouseKind, point: (u32, u32), (_, height): (usize, usize)) -> MouseInput {
    let rows = i32::try_from(height.saturating_mul(3)).unwrap_or(i32::MAX);
    MouseInput {
        button: MouseButton::None,
        delta_y: if kind == MouseKind::ScrollUp {
            -rows
        } else {
            rows
        },
        ..button(CdpMouse::MouseWheel, point, 0, 0)
    }
}

#[derive(Debug, Default)]
pub struct Clicks {
    last: Option<((u16, u16), Instant)>,
    count: u8,
}

impl Clicks {
    /// A press on the same cell within 400 ms counts on, up to a triple click.
    pub fn press(&mut self, at: (u16, u16), now: Instant) -> u8 {
        let again = self.last.is_some_and(|(cell, when)| {
            cell == at && now.saturating_duration_since(when) <= DOUBLE_CLICK
        });
        self.count = if again {
            self.count.saturating_add(1).min(3)
        } else {
            1
        };
        self.last = Some((at, now));
        self.count
    }
}

/// A key as Chrome's keyDown then keyUp; ctrl and shift ride along as the CDP bitmask.
pub fn key_inputs(key: &KeyEvent) -> Vec<KeyInput> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let modifiers = u8::from(ctrl) * 2 + u8::from(key.modifiers.contains(KeyModifiers::SHIFT)) * 8;
    let name = match key.code {
        KeyCode::Char(c) => {
            let typed = c.is_ascii_alphanumeric() || c == ' ';
            let vk = u32::from(c.to_ascii_uppercase());
            let (text, vk) = ((!ctrl).then(|| c.to_string()), if typed { vk } else { 0 });
            return KeyInput::pair(&c.to_string(), text, vk, modifiers).into();
        }
        KeyCode::Enter => "Enter",
        KeyCode::Backspace => "Backspace",
        KeyCode::Tab => "Tab",
        KeyCode::Esc => "Escape",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        KeyCode::End => "End",
        KeyCode::Home => "Home",
        KeyCode::Left => "ArrowLeft",
        KeyCode::Up => "ArrowUp",
        KeyCode::Right => "ArrowRight",
        KeyCode::Down => "ArrowDown",
        KeyCode::Delete => "Delete",
        _ => return Vec::new(),
    };
    KeyInput::named(name, modifiers).map_or_else(Vec::new, Vec::from)
}

fn frame_ids(pane: PaneId) -> [u32; 2] {
    let base = FRAME_ID_BASE.saturating_add(pane.raw().saturating_mul(2));
    [base, base.saturating_add(1)]
}

/// Every browser page on the tab, uncovered and with a frame, placed over its rect; a new
/// frame goes to the pane's other id before the old one is deleted, so nothing blinks.
pub fn place(app: &mut App, out: &mut impl Write) {
    let mut want: BTreeMap<PaneId, (Rect, u64, &str)> = BTreeMap::new();
    if let Some(hits) = &app.hits {
        for (id, _) in &hits.panes {
            let Some(PaneContent::Browser(pane)) = app.state.panes.get(id).map(|p| &p.content)
            else {
                continue;
            };
            let covered = hits.covered(pane.page);
            if let (Some((seq, png)), false) = (&pane.frame, covered || pane.page.is_empty()) {
                let dims = pane.still.then_some(pane.dims).flatten();
                let rect = fitted(pane.page, dims, crate::chrome::cell_pixels());
                want.insert(*id, (rect, *seq, png.as_str()));
            }
        }
        if let Some((id, page)) = &app.state.chat_page
            && let Some((seq, png)) = page.frame()
            && !hits.covered(page.area())
        {
            want.insert(*id, (page.area(), seq, png));
        }
    }
    let out = std::cell::RefCell::new(out);
    crate::placed::reconcile(
        want,
        &mut app.state.browser_placed,
        &mut |pane: PaneId, old: Option<u32>| {
            let [even, odd] = frame_ids(pane);
            if old == Some(even) { odd } else { even }
        },
        &mut |_: PaneId, rect: Rect, png: &&str, id: u32| {
            let mut out = out.borrow_mut();
            yi_tui::orb::kitty::transmit_base64(&mut *out, id, png, "f=100").is_ok()
                && yi_tui::orb::kitty::place(&mut *out, id, rect.x, rect.y, rect.width, rect.height)
                    .is_ok()
        },
        &mut |_: PaneId, id: u32| {
            let _ = yi_tui::orb::kitty::delete_id(&mut *out.borrow_mut(), id);
        },
    );
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        for chunk in chars.chunks(width) {
            out.push(chunk.iter().collect());
        }
    }
    out
}

/// The cell rect a picture of `dims` pixels fills inside `page`, its aspect ratio kept and the
/// rest of the pane left around it; the whole page when its size is unknown.
pub fn fitted(page: Rect, dims: Option<(u32, u32)>, (cell_w, cell_h): (usize, usize)) -> Rect {
    let Some((w, h)) = dims else {
        return page;
    };
    if page.is_empty() || w == 0 || h == 0 || cell_w == 0 || cell_h == 0 {
        return page;
    }
    let avail_w = f64::from(page.width) * cell_w as f64;
    let avail_h = f64::from(page.height) * cell_h as f64;
    let scale = (avail_w / f64::from(w)).min(avail_h / f64::from(h));
    let cols = ((f64::from(w) * scale) / cell_w as f64)
        .round()
        .clamp(1.0, f64::from(page.width)) as u16;
    let rows = ((f64::from(h) * scale) / cell_h as f64)
        .round()
        .clamp(1.0, f64::from(page.height)) as u16;
    Rect {
        x: page.x + (page.width.saturating_sub(cols)) / 2,
        y: page.y + (page.height.saturating_sub(rows)) / 2,
        width: cols,
        height: rows,
    }
}
#[cfg(test)]
impl BrowserPane {
    pub(crate) fn driven(browser: Browser, page: Rect) -> Self {
        let mut pane = Self::new(Some("http://localhost:1/".to_owned()));
        let cell = crate::chrome::cell_pixels();
        (pane.page, pane.scale) = (page, device_scale(cell));
        pane.size = css_size(page, css_cell(cell));
        pane.engine = Engine::Live(Box::new(browser));
        pane
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_pane_carries_the_files_own_bytes() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-picture-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let shot = dir.join("shot.png");
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        std::fs::write(&shot, &png)?;
        let pane = BrowserPane::picture(&shot);
        assert_eq!(pane.url, shot.display().to_string());
        assert!(pane.editing.is_none());
        let (_, frame) = pane.frame.as_ref().ok_or("a frame")?;
        assert_eq!(frame, &yi_types::encoding::base64(&png));
        assert!(pane.still);
        assert!(matches!(pane.engine, Engine::Idle));
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a picture stretched to fill its pane (filling both sides regardless of its
    /// own shape) or placed off-centre: the rect keeps the image's aspect ratio inside the
    /// pane's width and height, and shrinks when the pane does.
    #[test]
    fn a_picture_pane_fits_its_image_to_the_pane_keeping_its_aspect_ratio() {
        let cell = (10, 20);
        let page = Rect::new(0, 1, 40, 20);
        assert_eq!(
            fitted(page, Some((400, 100)), cell),
            Rect::new(0, 8, 40, 5),
            "a wide image on a wide page keeps its 4:1 shape, centred vertically"
        );
        let narrow = Rect::new(2, 3, 20, 20);
        assert_eq!(
            fitted(narrow, Some((400, 100)), cell),
            Rect::new(2, 11, 20, 3),
            "narrower pane: the same picture resizes"
        );
        let tall = Rect::new(0, 1, 20, 20);
        assert_eq!(
            fitted(tall, Some((100, 400)), cell),
            Rect::new(5, 1, 10, 20),
            "a tall image fits the page's height and is centred"
        );
        assert_eq!(
            fitted(page, None, cell),
            page,
            "an unknown size keeps the whole page"
        );
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend(b"IHDR");
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0]);
        bytes
    }

    /// Dies with a picture placed over the whole pane rect: the placement rect is the fitted
    /// one, so it follows the pane's width and height at the image's own aspect ratio.
    #[test]
    fn a_picture_is_placed_at_its_fitted_rect() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-picture-fit-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let shot = dir.join("wide.png");
        std::fs::write(&shot, png_header(400, 100))?;
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let mut browser = BrowserPane::picture(&shot);
        browser.page = Rect::new(2, 3, 40, 20);
        let expect = fitted(browser.page, Some((400, 100)), crate::chrome::cell_pixels());
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = PaneContent::Browser(Box::new(browser));
        }
        app.hits = Some(crate::render::Hits {
            panes: vec![(pane, Rect::new(0, 0, 50, 30))],
            ..crate::render::Hits::default()
        });
        let mut out = Vec::new();
        place(&mut app, &mut out);
        let placed = String::from_utf8_lossy(&out).into_owned();
        assert!(
            placed.contains(&format!(",c={},r={}", expect.width, expect.height)),
            "the placement rect is the fitted one: {placed:?}"
        );
        assert!(
            placed.contains(&format!("\u{1b}[{};{}H", expect.y + 1, expect.x + 1)),
            "the placement starts at the fitted corner: {placed:?}"
        );
        let smaller = Rect::new(2, 3, 20, 20);
        let refit = fitted(smaller, Some((400, 100)), crate::chrome::cell_pixels());
        if let Some(PaneContent::Browser(browser)) =
            app.state.panes.get_mut(&pane).map(|p| &mut p.content)
        {
            browser.page = smaller;
        }
        out.clear();
        place(&mut app, &mut out);
        let resized = String::from_utf8_lossy(&out).into_owned();
        assert!(
            resized.contains(&format!(",c={},r={}", refit.width, refit.height)),
            "a resized pane refits the picture: {resized:?}"
        );
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a linked picture drawn as its bytes rather than fitted into its rows, typed as
    /// the wrong image, or a linked page wrapped as a picture instead of run as itself.
    #[test]
    fn a_linked_picture_becomes_a_fitted_page_and_a_linked_page_runs_as_written()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../runtime/tests/fixtures/documents/checker.png");
        let png = std::fs::read(&fixtures)?;
        let html = picture_html(&fixtures)?;
        let data = format!(
            "src=\"data:image/png;base64,{}\"",
            yi_types::encoding::base64(&png)
        );
        assert!(
            html.contains(&data) && html.contains("max-width:100%"),
            "{html:.80}"
        );
        let dir = std::env::temp_dir().join(format!("yi-picture-linked-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let page = dir.join("report.HTML");
        std::fs::write(&page, "<h1>made by the model</h1>")?;
        assert_eq!(picture_html(&page)?, "<h1>made by the model</h1>");
        let photo = dir.join("shot.jpeg");
        std::fs::write(&photo, [0xFF, 0xD8, 0xFF])?;
        assert!(picture_html(&photo)?.contains("data:image/jpeg;base64,/9j/"));
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn linked_pages_refuse_files_over_eight_mib() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-page-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        for name in ["page.html", "picture.png"] {
            let path = dir.join(name);
            let file = std::fs::File::create(&path)?;
            file.set_len(8 * 1024 * 1024)?;
            assert!(picture_html(&path).is_ok(), "{name} at the limit");
            file.set_len(8 * 1024 * 1024 + 1)?;
            let Err(error) = picture_html(&path) else {
                return Err(format!("{name} over the limit was drawn").into());
            };
            assert!(error.to_string().contains("8388608"), "{error}");
        }
        let Err(error) = picture_html(std::path::Path::new("/dev/zero")) else {
            return Err("a stream over the limit was drawn".into());
        };
        assert!(error.to_string().contains("8388608"), "{error}");
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// A frame reaches kitty as an f=100 transmit on the pane's id and one placement over the
    /// page; the next frame swaps to the other id and deletes the first.
    #[test]
    fn a_new_frame_swaps_ids_and_a_closed_pane_deletes_its_image()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let pane = app.state.focused_pane_id().ok_or("a pane")?;
        let mut browser = BrowserPane::new(Some("http://localhost:1/".to_owned()));
        browser.page = Rect::new(2, 3, 20, 8);
        browser.frame = Some((0, "iVBORw0KGgo=".to_owned()));
        if let Some(slot) = app.state.panes.get_mut(&pane) {
            slot.content = PaneContent::Browser(Box::new(browser));
        }
        app.hits = Some(crate::render::Hits {
            panes: vec![(pane, Rect::new(0, 0, 40, 20))],
            ..crate::render::Hits::default()
        });
        let [even, odd] = frame_ids(pane);
        let mut out = Vec::new();
        place(&mut app, &mut out);
        let first = String::from_utf8_lossy(&out).into_owned();
        assert!(first.contains(&format!("f=100,a=t,i={even},")), "{first:?}");
        assert!(
            first.contains(&format!("a=p,i={even},p=1,q=2,C=1,c=20,r=8")),
            "{first:?}"
        );
        out.clear();
        place(&mut app, &mut out);
        assert!(out.is_empty(), "an unchanged frame writes nothing");
        if let Some(PaneContent::Browser(browser)) =
            app.state.panes.get_mut(&pane).map(|p| &mut p.content)
        {
            browser.frame = Some((1, "iVBORw0KGgo=".to_owned()));
        }
        place(&mut app, &mut out);
        let second = String::from_utf8_lossy(&out).into_owned();
        assert!(second.contains(&format!("a=t,i={odd},")), "{second:?}");
        assert!(
            second.ends_with(&format!("a=d,d=I,i={even},q=2\u{1b}\\")),
            "{second:?}"
        );
        out.clear();
        app.hits = Some(crate::render::Hits::default());
        place(&mut app, &mut out);
        assert_eq!(
            String::from_utf8_lossy(&out),
            format!("\u{1b}_Ga=d,d=I,i={odd},q=2\u{1b}\\")
        );
        Ok(())
    }

    /// Incident: a title read the text after the last `://`, so a page's own path could pose as
    /// its host in the tab.
    #[test]
    fn the_title_names_the_host_the_url_connects_to() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let cases = [
            (
                "https://evil.example/go?next=https://github.com",
                "evil.example",
            ),
            (
                "https://github.com@evil.example:8443/x",
                "evil.example:8443",
            ),
            ("http://evil.com\\@localhost:8080/", "evil.com"),
            ("about:blank", "about:blank"),
        ];
        for (url, want) in cases {
            let mut pane = BrowserPane::new(Some(url.to_owned()));
            let (title, _) = pane.view(Rect::new(0, 0, 60, 6), true, &theme);
            assert_eq!(title, format!("◎ {want}"), "{url}");
        }
    }

    #[test]
    fn a_navigation_failure_is_a_notice_over_a_live_engine()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut pane = BrowserPane::new(Some("http://localhost:1/".to_owned()));
        pane.engine = Engine::Idle;
        pane.absorb(vec![Update::NavigateFailed("DNS: not found".to_owned())]);
        assert!(
            !matches!(pane.engine, Engine::Failed(_)),
            "a navigation failure never fails the engine"
        );
        let (_, lines) = pane.view(Rect::new(0, 0, 60, 6), true, &theme);
        let drawn: String = lines.iter().map(|line| line.to_string()).collect();
        assert!(
            drawn.contains("[couldn't open the page: DNS: not found]"),
            "{drawn:?}"
        );
        pane.absorb(vec![Update::Url("http://ok/".to_owned())]);
        let (_, lines) = pane.view(Rect::new(0, 0, 60, 6), true, &theme);
        let drawn: String = lines.iter().map(|line| line.to_string()).collect();
        assert!(!drawn.contains("couldn't open the page"), "{drawn:?}");
        Ok(())
    }

    #[test]
    fn a_skipped_frame_is_a_notice_and_never_fails_the_engine() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut pane = BrowserPane::new(Some("http://localhost:1/".to_owned()));
        pane.engine = Engine::Idle;
        pane.absorb(vec![Update::Skipped(
            "a CDP frame passed 33554432 bytes".to_owned(),
        )]);
        assert!(!matches!(pane.engine, Engine::Failed(_)));
        let (_, lines) = pane.view(Rect::new(0, 0, 70, 6), true, &theme);
        let drawn: String = lines.iter().map(|line| line.to_string()).collect();
        assert!(
            drawn.contains("[skipped a frame from Chrome: a CDP frame passed"),
            "{drawn:?}"
        );
    }

    /// Incident: a press the page still held ends when an overlay takes its release, so the
    /// MouseReleased the overlay swallowed is sent and the drag is not kept alive.
    #[test]
    fn a_release_taken_by_an_overlay_ends_the_page_drag() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut pane = BrowserPane::new(Some("http://localhost:1/".to_owned()));
        pane.page = Rect::new(0, 1, 20, 8);
        pane.mouse(MouseKind::Down, 2, 2, (8, 16));
        pane.mouse(MouseKind::Up, 2, 2, (8, 16));
        assert!(!pane.pressed());
        pane.mouse(MouseKind::Down, 2, 2, (8, 16));
        assert!(pane.pressed());
        pane.release((8, 16));
        assert!(!pane.pressed(), "the overlay's takeover ends the drag");
        Ok(())
    }

    /// No Chrome on a machine with a pin: every browser pane shows the install row while one
    /// `yi plugin add chrome` runs, then the install's own error line.
    #[test]
    fn a_missing_chrome_runs_one_install_and_shows_its_row_then_its_error()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("yi-chrome-install-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let stub = dir.join("yi");
        std::fs::write(
            &stub,
            "#!/bin/sh\necho \"$@\" >> \"$0.calls\"\nwhile [ ! -e \"$0.go\" ]; do sleep 0.01; done\n\
             echo 'downloading chrome 155.0.8059.39' >&2\n\
             echo 'error: couldn'\\''t download chrome 155.0.8059.39: refused' >&2\nexit 1\n",
        )?;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))?;
        let mut chrome = Chrome {
            engine: BrowserEngine::Chrome,
            configured: None,
            pinned: Some(Pinned {
                program: dir.join("absent/chrome-headless-shell"),
                version: "155.0.8059.39".to_owned(),
                dir: dir.join("plugins/chrome/155.0.8059.39"),
            }),
            installer: Some(stub.clone()),
            install: Install::Idle,
        };
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let looked = ["/Applications/Google Chrome.app".to_owned()];
        let mut panes = [BrowserPane::new(None), BrowserPane::new(None)];
        for pane in &mut panes {
            pane.engine = chrome.missing(&looked);
        }
        let row = format!(
            "[installing chrome-headless-shell 155.0.8059.39 (~100 MB) with `yi plugin add \
             chrome` · {}]",
            dir.join("plugins/chrome/155.0.8059.39").display()
        );
        let shown = |pane: &mut BrowserPane| -> String {
            let (_, lines) = pane.view(Rect::new(0, 0, 400, 6), true, &theme);
            lines.get(1).map(ToString::to_string).unwrap_or_default()
        };
        for pane in &mut panes {
            assert_eq!(shown(pane), row);
            assert!(
                !pane.pump(true, (8, 16), &mut chrome),
                "nothing changes mid-install"
            );
        }
        std::fs::write(dir.join("yi.go"), "")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while panes
            .iter()
            .any(|pane| matches!(pane.engine, Engine::Installing(_)))
        {
            if Instant::now() > deadline {
                return Err("the install never finished".into());
            }
            for pane in &mut panes {
                pane.pump(true, (8, 16), &mut chrome);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for pane in &mut panes {
            assert_eq!(
                shown(pane),
                "[browser: error: couldn't download chrome 155.0.8059.39: refused]"
            );
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("yi.calls"))?,
            "plugin add chrome\n",
            "two panes, one install"
        );
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
