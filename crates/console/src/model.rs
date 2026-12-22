use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender};

use agent_client_protocol_schema::v2 as acp;
use ratatui::layout::Direction;
use yi_tui::app::{CommandReceiver, CommandSender};
use yi_tui::{AskChoice, UiEvent};
use yi_types::status_mark::StatusMark;

use crate::app::port::RemotePort;
use crate::layout::{PaneId, PaneIds, TileLayout};
pub use crate::primes::Primes;

pub use yi_types::wire::SessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64);

/// Invariant: status crosses agent state with the seen bit — "done,
/// unlooked-at" must render louder than idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Blocked,
    Working,
    DoneUnseen,
    Idle,
    Unknown,
}

impl SessionStatus {
    pub fn mark(self) -> StatusMark {
        match self {
            Self::Blocked => StatusMark::NeedsYou,
            Self::Working => StatusMark::Working,
            Self::DoneUnseen => StatusMark::DoneUnseen,
            Self::Idle => StatusMark::Idle,
            Self::Unknown => StatusMark::Unknown,
        }
    }

    pub fn glyph(self) -> &'static str {
        self.mark().glyph()
    }

    pub fn need(self) -> usize {
        match self {
            Self::Blocked => 0,
            Self::DoneUnseen => 1,
            Self::Working => 2,
            Self::Idle => 3,
            Self::Unknown => 4,
        }
    }

    pub fn from_state(state: &acp::StateUpdate, seen: bool) -> Self {
        match state {
            acp::StateUpdate::Running(_) => Self::Working,
            acp::StateUpdate::RequiresAction(_) => Self::Blocked,
            acp::StateUpdate::Idle(_) if seen => Self::Idle,
            acp::StateUpdate::Idle(_) => Self::DoneUnseen,
            _ => Self::Unknown,
        }
    }

    pub fn from_ledger(state: &str, unseen: u64) -> Self {
        match state {
            "running" => Self::Working,
            "requires_action" => Self::Blocked,
            "idle" => {
                if unseen > 0 {
                    Self::DoneUnseen
                } else {
                    Self::Idle
                }
            }
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: SessionId,
    pub root: String,
    pub status: SessionStatus,
    pub attached: bool,
    pub name: Option<String>,
    pub created_ms: u64,
    pub last_ms: u64,
    pub pinned: Option<u64>,
}

impl SessionRow {
    /// A session is named by its first prompt; until then it is a new chat, not a name.
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| "New chat".to_owned())
    }

    pub fn seed(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id.0)
    }

    pub fn recency(&self) -> u64 {
        self.last_ms.max(self.created_ms)
    }
}

pub struct Group {
    pub root: Option<String>,
    pub rows: Vec<usize>,
    pub folded: bool,
}

/// Where the sidebar's cursor rests: a group's fold header, or a session's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Group(String),
    Row(usize),
}

/// One entry of the painted order: a header carries the group it heads, a row the group it is
/// drawn under, so the painter reads both without a second traversal.
pub(crate) enum Painted<'a> {
    Header(&'a str, &'a Group),
    Row(&'a Group, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Rail,
    Full,
    Hidden,
}

impl SidebarMode {
    pub fn next(self) -> Self {
        match self {
            Self::Rail => Self::Full,
            Self::Full => Self::Hidden,
            Self::Hidden => Self::Rail,
        }
    }

    /// The name `console.sidebar` carries in config.json.
    pub fn key(self) -> &'static str {
        match self {
            Self::Rail => "rail",
            Self::Full => "full",
            Self::Hidden => "hidden",
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "row ages and a fresh session's birth are read against the wall clock"
)]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Sidebar,
    Panes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Connected,
    Disconnected { reason: String },
}

/// Solo's chat bound to one pane: the same `App`, fed over the daemon link.
pub struct Chat {
    pub app: yi_tui::app::App,
    pub(crate) pages: crate::app::browser::LinkedCache,
    pub port: RemotePort,
    pub orb: yi_tui::orb::Tick,
    pub phase: usize,
    pub logos: yi_tui::logos::Tick,
    pub card: yi_tui::question::CardTick,
    pub(crate) slot: Option<crate::app::ids::Slot>,
    pub ask: Option<PendingAsk>,
    pub events: (Sender<UiEvent>, Receiver<UiEvent>),
    pub commands: (CommandSender, CommandReceiver),
}

/// A permission the worker asked, answered by the chat's own popup.
pub struct PendingAsk {
    /// Wire id of the worker-originated request, echoed back in the response.
    pub request_id: String,
    pub reply: Receiver<AskChoice>,
    pub options: Vec<acp::PermissionOption>,
}

pub type SessionOptions = BTreeMap<SessionId, Vec<acp::SessionConfigOption>>;

pub const KEPT_CELLS: usize = 50;
pub const IMAGE_BYTES_MAX: usize = 512 * 1024;
pub const IMAGES_PER_CELL: usize = 4;

#[derive(Debug, Clone, Default)]
pub struct NbCell {
    pub call_id: String,
    /// Invariant: never renumbered, so the first kept cell's number is one past the drops.
    pub number: usize,
    pub code: String,
    pub stdout: String,
    pub stdout_capped: bool,
    pub stderr: String,
    pub result: Option<String>,
    /// The display-bundle mime the kernel named for `result`, absent when it named none.
    pub result_mime: Option<String>,
    pub result_capped: bool,
    pub error: Option<String>,
    /// Invariant: only the session's newest cell with images keeps their base64; every cell keeps
    /// `image_bytes`, their lengths, for its size rows.
    pub images: Vec<String>,
    pub image_bytes: Vec<usize>,
    pub dropped_image_bytes: Vec<usize>,
    pub images_past_limit: usize,
    pub displays: Vec<(String, String)>,
    pub display_bytes: Vec<(String, usize)>,
    pub duration_ms: Option<u64>,
    pub running: bool,
}

/// Invariant: rows drawn under a key (the width, and for Review its scope, note and the diff's
/// revision) and the palette that painted them, redrawn when either moves; a new pane starts empty.
pub type Drawn<K, V = Rows> = Option<(K, u64, V)>;
pub type Rows = Vec<ratatui::text::Line<'static>>;
pub type ReviewKey = (usize, usize, ReviewScope, String, u64);

/// What a pane shows: the provider seam — a new kind is a new variant plus
/// its render arm, nothing else.
pub enum PaneContent {
    Session {
        session: Option<SessionId>,
        chat: Option<Box<Chat>>,
    },
    Child {
        session: SessionId,
        child: String,
        name: String,
        chat: Box<Chat>,
    },
    Markdown {
        path: String,
        source: String,
        workdir: String,
        drawn: Drawn<usize>,
    },
    Diff {
        path: String,
        source: String,
        workdir: String,
        drawn: Drawn<usize>,
    },
    Notebook {
        session: Option<SessionId>,
        full: bool,
        /// Invariant: the rows drawn at a width and palette, cleared by every cell update and by `v`.
        drawn: Drawn<usize>,
    },
    SessionDiff {
        session: SessionId,
        scope: ReviewScope,
        drawn: Drawn<ReviewKey, crate::panes::Review>,
        ui: crate::panes::ReviewUi,
    },
    Terminal(Box<crate::pty::Pty>),
    Editor(Box<crate::editor_view::Tabs>),
    Settings(Box<crate::settings::Settings>),
    Browser(Box<crate::browser::BrowserPane>),
}

pub use crate::editor_model::{Editor, RowsKey};

pub struct FileDiff {
    pub patch: String,
    pub added: u64,
    pub removed: u64,
    pub tracked: bool,
    pub serving: Option<String>,
    pub turn: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewScope {
    #[default]
    Branch,
    Turn,
    Session,
}

impl ReviewScope {
    pub fn next(self) -> Self {
        match self {
            Self::Branch => Self::Turn,
            Self::Turn => Self::Session,
            Self::Session => Self::Branch,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::Turn => "turn",
            Self::Session => "session",
        }
    }
}

#[derive(Default)]
pub struct SessionDiff {
    pub files: Vec<(String, FileDiff)>,
    pub turn: u64,
    pub reads: BTreeMap<String, u32>,
    pub branch: Option<yi_types::lane::BranchDiff>,
    pub branch_due: bool,
    pub selected: usize,
    pub why: BTreeMap<String, Vec<String>>,
    pub why_due: Option<(String, Vec<u32>)>,
    /// The title a second `l` lands under; any other key clears it.
    pub land_armed: Option<String>,
    pub rev: u64,
    pub dropped_at_turn: BTreeMap<String, u64>,
}

pub const MAX_DIFF_FILES: usize = 512;
pub const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;

impl SessionDiff {
    pub fn insert(&mut self, path: String, file: FileDiff) {
        self.dropped_at_turn.remove(&path);
        self.files.retain(|(existing, _)| *existing != path);
        self.files.push((path, file));
        while self.files.len() > MAX_DIFF_FILES || self.bytes() > MAX_DIFF_BYTES {
            if self.files.len() <= 1 {
                break;
            }
            let (gone, file) = self.files.remove(0);
            self.dropped_at_turn.insert(gone, file.turn);
        }
    }

    pub fn file_mut(&mut self, path: &str) -> Option<&mut FileDiff> {
        self.files
            .iter_mut()
            .find(|(existing, _)| existing == path)
            .map(|(_, file)| file)
    }

    fn bytes(&self) -> usize {
        self.files.iter().map(|(_, file)| file.patch.len()).sum()
    }

    pub fn totals(&self) -> (u64, u64) {
        self.files.iter().fold((0, 0), |(a, r), (_, file)| {
            (a.saturating_add(file.added), r.saturating_add(file.removed))
        })
    }
}

pub struct Pane {
    pub content: PaneContent,
    pub scroll_from_bottom: usize,
}

impl Pane {
    pub fn empty_session() -> Self {
        Self {
            content: PaneContent::Session {
                session: None,
                chat: None,
            },
            scroll_from_bottom: 0,
        }
    }

    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let mut follows = false;
        if delta < 0
            && self.scroll_from_bottom == 0
            && let PaneContent::Session {
                chat: Some(chat), ..
            } = &mut self.content
            && chat.app.follow() == yi_types::config::FollowMode::Still
        {
            chat.app.advance_follow(delta.unsigned_abs());
            follows = true;
        }
        let before = self.scroll_from_bottom;
        self.scroll_from_bottom = if delta >= 0 {
            self.scroll_from_bottom.saturating_add(delta.unsigned_abs())
        } else {
            self.scroll_from_bottom.saturating_sub(delta.unsigned_abs())
        };
        follows || self.scroll_from_bottom != before
    }

    pub fn session(&self) -> Option<&SessionId> {
        match &self.content {
            PaneContent::Session { session, .. } | PaneContent::Notebook { session, .. } => {
                session.as_ref()
            }
            PaneContent::Markdown { .. }
            | PaneContent::Diff { .. }
            | PaneContent::Child { .. }
            | PaneContent::SessionDiff { .. }
            | PaneContent::Terminal(_)
            | PaneContent::Editor(_)
            | PaneContent::Settings(_)
            | PaneContent::Browser(_) => None,
        }
    }

    pub(crate) fn fills_frame(&self) -> bool {
        matches!(self.content, PaneContent::Terminal(_))
    }

    pub fn take_ask(&mut self) -> Option<PendingAsk> {
        match &mut self.content {
            PaneContent::Session {
                chat: Some(chat), ..
            } => chat.ask.take(),
            _ => None,
        }
    }
}

pub struct Tab {
    pub layout: TileLayout,
    pub zoomed: bool,
    /// The terminal pane a run chip of this tab fed last; a press reuses it rather than split.
    pub chip_terminal: Option<PaneId>,
}

/// The other machine's daemon this console joined: this machine's disk is not the one its
/// sessions work on.
#[derive(Debug, Clone)]
pub struct RemoteHome {
    pub host: String,
    pub ssh: String,
    pub workspace: Option<String>,
}

pub enum Mode {
    Normal,
    Prefix,
    Navigator { query: String, selected: usize },
    Menu(crate::menu::Menu),
}

pub struct ConsoleState {
    pub root: String,
    pub link: Link,
    /// The network path a link to another machine takes, as its dialer read it on connect.
    pub route: Option<String>,
    pub sessions: BTreeMap<SessionId, SessionRow>,
    pub order: Vec<SessionId>,
    /// Invariant: a row the console first saw unnamed prints its name once when it arrives; a row
    /// restored with its name already stored never does, so a resumed session does not reprint it.
    pub named_at: BTreeMap<SessionId, std::time::Instant>,
    pub unnamed: std::collections::BTreeSet<SessionId>,
    pub selected: usize,
    /// Invariant: the cursor rests on a header or a session, never both, so landing on a
    /// folded group's header leaves the session it came from in `selected`.
    pub header: Option<String>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub panes: BTreeMap<PaneId, Pane>,
    pub pane_ids: PaneIds,
    pub zone: Zone,
    pub mode: Mode,
    pub banner: Option<String>,
    pub orphan_asks: Vec<(String, acp::RequestPermissionRequest)>,
    pub rewriters: BTreeMap<SessionId, yi_types::config::RewriteLength>,
    pub suggesters: std::collections::BTreeSet<SessionId>,
    pub dropped_frames: u64,
    pub quit: bool,
    pub sidebar: SidebarMode,
    pub sidebar_cols: usize,
    sidebar_focus: bool,
    pub cursor_moved: bool,
    pub diffs: BTreeMap<SessionId, SessionDiff>,
    pub notebooks: BTreeMap<SessionId, Vec<NbCell>>,
    pub side_opened: std::collections::BTreeSet<SessionId>,
    /// Sessions whose live AgentStart or AgentEnd came after their resume went out, so the
    /// reply's running flag is older than what the pane already knows.
    pub edged: std::collections::BTreeSet<SessionId>,
    pub auto_side: bool,
    pub auto_watch: bool,
    pub title: Option<yi_tui::title::Scene>,
    pub title_start: std::time::Instant,
    pub title_frame: Option<std::time::Instant>,
    pub window_title_pulse_start: Option<std::time::Instant>,
    pub title_cache: yi_tui::title::Cache,
    pub chat_pace: u16,
    pub chat_follow: yi_types::config::FollowMode,
    pub chat_subagent_linger: std::time::Duration,
    pub chat_assist: Option<(yi_tui::assist::AssistSettings, std::path::PathBuf)>,
    pub follow_fallback: yi_types::config::FollowMode,
    pub open_apps: Vec<String>,
    pub session_options: SessionOptions,
    pub folded: std::collections::BTreeSet<String>,
    pub children: BTreeMap<SessionId, Vec<yi_types::subagent::ChildUpdate>>,
    pub children_evicted:
        BTreeMap<SessionId, std::collections::BTreeSet<yi_types::subagent::ChildId>>,
    pub parked: BTreeMap<SessionId, Box<Chat>>,
    pub chrome: crate::browser::Chrome,
    pub browser_placed: BTreeMap<PaneId, crate::placed::Placed>,
    pub notebook_page: Option<(PaneId, crate::browser::NotebookPage)>,
    pub chat_page: Option<(PaneId, crate::browser::NotebookPage)>,
    pub home: Option<String>,
    pub remote: Option<RemoteHome>,
    /// The Files sidebar on the right edge; it stays up while a file opens in a pane beside it.
    pub files: Option<crate::files::Files>,
    /// A press on a panel source, a drag of it once it moves; the zone under the pointer is lit.
    pub(crate) snap: Option<crate::app::snap::Drag>,
    /// The mouse pointer shape last asked of the terminal (OSC 22), so only a change is sent.
    pub(crate) pointer: &'static str,
    pub side: crate::sidebar::SideUi,
    pub theme_preview: Option<crate::settings::ThemePreview>,
}

impl ConsoleState {
    pub fn new(root: String) -> Self {
        let mut pane_ids = PaneIds::default();
        let (layout, first) = TileLayout::new(&mut pane_ids);
        let mut panes = BTreeMap::new();
        panes.insert(first, Pane::empty_session());
        Self {
            root,
            link: Link::Connecting,
            sessions: BTreeMap::new(),
            order: Vec::new(),
            named_at: BTreeMap::new(),
            unnamed: std::collections::BTreeSet::new(),
            selected: 0,
            header: None,
            tabs: vec![Tab {
                layout,
                zoomed: false,
                chip_terminal: None,
            }],
            active_tab: 0,
            panes,
            pane_ids,
            zone: Zone::Sidebar,
            mode: Mode::Normal,
            banner: None,
            route: None,
            orphan_asks: Vec::new(),
            rewriters: BTreeMap::new(),
            suggesters: std::collections::BTreeSet::new(),
            dropped_frames: 0,
            sidebar: SidebarMode::Rail,
            sidebar_cols: 0,
            sidebar_focus: false,
            cursor_moved: false,
            diffs: BTreeMap::new(),
            notebooks: BTreeMap::new(),
            side_opened: std::collections::BTreeSet::new(),
            edged: std::collections::BTreeSet::new(),
            auto_side: true,
            auto_watch: false,
            title: None,
            title_start: std::time::Instant::now(),
            title_frame: None,
            window_title_pulse_start: None,
            title_cache: yi_tui::title::Cache::default(),
            chat_pace: 0,
            chat_follow: yi_types::config::FollowMode::Page,
            chat_subagent_linger: std::time::Duration::from_secs(20),
            chat_assist: None,
            follow_fallback: yi_types::config::FollowMode::Page,
            open_apps: Vec::new(),
            session_options: BTreeMap::new(),
            folded: std::collections::BTreeSet::new(),
            children: BTreeMap::new(),
            children_evicted: BTreeMap::new(),
            parked: BTreeMap::new(),
            chrome: crate::browser::Chrome::default(),
            browser_placed: BTreeMap::new(),
            notebook_page: None,
            chat_page: None,
            home: None,
            remote: None,
            files: None,
            snap: None,
            pointer: "",
            side: crate::sidebar::SideUi::default(),
            theme_preview: None,
            quit: false,
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active_tab)
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.tab().map(|tab| tab.layout.focused())
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.panes.get(&self.focused_pane_id()?)
    }

    pub fn focused_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focused_pane_id()?;
        self.panes.get_mut(&id)
    }

    pub fn focused_session(&self) -> Option<SessionId> {
        self.focused_pane()?.session().cloned()
    }

    /// True when any pane in any tab shows the session (attachment must
    /// survive that pane losing focus).
    pub fn session_visible(&self, id: &SessionId) -> bool {
        self.panes.values().any(|pane| pane.session() == Some(id))
    }

    /// Invariant: a red gate is known only from a chat's landing stream, so a session no pane
    /// or parked chat holds ranks by its status alone.
    pub fn need_of(&self, row: &SessionRow) -> usize {
        let red = self.chat(&row.id).is_some_and(|chat| chat.app.gate_red());
        match row.status.need() {
            need @ (0 | 1) => need,
            _ if red => 2,
            need => need.saturating_add(1),
        }
    }

    /// Every chat showing the session, across every tab.
    pub fn chat(&self, id: &SessionId) -> Option<&Chat> {
        self.panes
            .values()
            .find_map(|pane| match &pane.content {
                PaneContent::Session {
                    session: Some(bound),
                    chat: Some(chat),
                } if bound == id => Some(chat.as_ref()),
                _ => None,
            })
            .or_else(|| self.parked.get(id).map(Box::as_ref))
    }

    pub fn chats_mut(&mut self, id: &SessionId) -> Vec<&mut Chat> {
        let parked = self.parked.get_mut(id).map(Box::as_mut);
        self.panes
            .values_mut()
            .filter_map(|pane| match &mut pane.content {
                PaneContent::Session {
                    session: Some(bound),
                    chat: Some(chat),
                } if bound == id => Some(chat.as_mut()),
                _ => None,
            })
            .chain(parked)
            .collect()
    }

    pub fn set_follow(&mut self, follow: yi_types::config::FollowMode) {
        self.chat_follow = follow;
        for chat in self
            .panes
            .values_mut()
            .filter_map(|pane| match &mut pane.content {
                PaneContent::Session {
                    chat: Some(chat), ..
                } => Some(chat.as_mut()),
                _ => None,
            })
            .chain(self.parked.values_mut().map(Box::as_mut))
        {
            chat.app.set_follow(follow);
        }
    }

    /// ponytail: evicts the lowest session id, not the least recent; order it if 8 is tight.
    pub fn park(&mut self, id: SessionId, chat: Box<Chat>) {
        if !self.parked.contains_key(&id) && self.parked.len() >= 8 {
            self.parked.pop_first();
        }
        self.parked.insert(id, chat);
    }

    pub fn selected_id(&self) -> Option<&SessionId> {
        self.order.get(self.selected)
    }

    pub fn upsert_row(&mut self, row: SessionRow) {
        match self.sessions.get_mut(&row.id) {
            Some(existing) => {
                existing.root = row.root;
                // Invariant: done stays loud until a focus clears it; no poll can.
                if !(existing.status == SessionStatus::DoneUnseen
                    && row.status == SessionStatus::Idle)
                {
                    existing.status = row.status;
                }
                existing.attached = row.attached;
                existing.name = row.name.or(existing.name.take());
                existing.created_ms = existing.created_ms.max(row.created_ms);
                existing.last_ms = existing.last_ms.max(row.last_ms);
            }
            None => {
                self.order.push(row.id.clone());
                self.sessions.insert(row.id.clone(), row);
            }
        }
        self.settle_cursor();
    }

    pub fn settle_cursor(&mut self) {
        if !self.cursor_moved
            && let Some(first) = self.visible_rows().first()
        {
            self.selected = *first;
        } else if self.selected >= self.order.len() {
            self.selected = self.order.len().saturating_sub(1);
        }
    }

    /// Starts a reveal for the row whose name just arrived, and only after the row was seen blank.
    pub fn tick_names(&mut self, now: std::time::Instant) {
        let Self {
            sessions,
            unnamed,
            named_at,
            ..
        } = self;
        for (id, row) in sessions {
            if row.name.as_deref().is_some_and(|name| !name.is_empty()) {
                if unnamed.remove(id) {
                    named_at.entry(id.clone()).or_insert(now);
                }
            } else {
                unnamed.insert(id.clone());
            }
        }
    }

    /// The name a row draws now: a prefix while it prints in, whole after or if it never had to.
    pub fn name_shown(&self, row: &SessionRow, now: std::time::Instant) -> String {
        let elapsed = self
            .named_at
            .get(&row.id)
            .map(|at| now.saturating_duration_since(*at));
        crate::chrome::name_shown(&row.label(), elapsed)
    }

    /// How long until the print-in finishes, while any row is still printing; `None` once settled.
    pub fn name_wake(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        self.named_at
            .values()
            .any(|at| now.saturating_duration_since(*at) < crate::chrome::NAME_REVEAL)
            .then_some(crate::chrome::NAME_FRAME)
    }

    pub fn cursor(&self) -> Slot {
        match &self.header {
            Some(root) => Slot::Group(root.clone()),
            None => Slot::Row(self.selected),
        }
    }

    /// The painted order: a full sidebar heads a group with its fold header, a folded group
    /// paints no row under it, and the rail paints no header.
    pub(crate) fn painted<'a>(&self, groups: &'a [Group]) -> Vec<Painted<'a>> {
        let mut painted = Vec::new();
        for group in groups {
            if let Some(root) = group.root.as_deref()
                && self.sidebar == SidebarMode::Full
            {
                painted.push(Painted::Header(root, group));
            }
            if !group.folded {
                painted.extend(group.rows.iter().map(|index| Painted::Row(group, *index)));
            }
        }
        painted
    }

    /// The slots in the order the sidebar paints them.
    pub fn slots(&self) -> Vec<Slot> {
        self.painted(&self.groups())
            .into_iter()
            .map(|painted| match painted {
                Painted::Header(root, _) => Slot::Group(root.to_owned()),
                Painted::Row(_, index) => Slot::Row(index),
            })
            .collect()
    }

    /// Invariant: the cursor steps over the painted order, header or session, so a folded
    /// group's header is reachable without a mouse, and `enter` there folds or unfolds it.
    pub fn move_cursor(&mut self, down: bool) {
        let slots = self.slots();
        let at = slots
            .iter()
            .position(|slot| *slot == self.cursor())
            .unwrap_or(0);
        let next = if down {
            at.saturating_add(1)
        } else {
            at.saturating_sub(1)
        };
        if let Some(slot) = slots.get(next) {
            match slot {
                Slot::Group(root) => self.header = Some(root.clone()),
                Slot::Row(index) => {
                    self.header = None;
                    self.selected = *index;
                }
            }
        }
        self.cursor_moved = true;
    }

    /// A folded group keeps its header, so the cursor stays on the one it folded.
    pub fn fold_from_header(&mut self, root: &str) {
        self.toggle_fold(root);
        self.header = Some(root.to_owned());
    }

    pub(crate) fn settle_visible(&mut self) {
        let slots = self.slots();
        if slots.contains(&self.cursor()) {
            return;
        }
        match slots
            .iter()
            .find(|slot| matches!(slot, Slot::Row(_)))
            .or_else(|| slots.first())
        {
            Some(Slot::Row(index)) => {
                self.header = None;
                self.selected = *index;
            }
            Some(Slot::Group(root)) => self.header = Some(root.clone()),
            None => self.header = None,
        }
    }

    pub fn set_session_status(&mut self, id: &SessionId, status: SessionStatus) {
        if let Some(row) = self.sessions.get_mut(id) {
            row.status = status;
        }
    }

    /// Invariant: a pinned row leaves its group, which stays when empty; the rail folds nothing.
    pub fn groups(&self) -> Vec<Group> {
        let row = |index: &usize| self.order.get(*index).and_then(|id| self.sessions.get(id));
        let mut pinned: Vec<usize> = (0..self.order.len())
            .filter(|index| row(index).is_some_and(|row| row.pinned.is_some()))
            .collect();
        pinned.sort_by_key(|index| row(index).and_then(|row| row.pinned));
        let mut groups = vec![Group {
            root: None,
            rows: pinned,
            folded: false,
        }];
        let mut buckets: Vec<(String, Vec<usize>)> = vec![(self.root.clone(), Vec::new())];
        let mut slot_of = std::collections::HashMap::from([(self.root.clone(), 0)]);
        for index in 0..self.order.len() {
            let Some(r) = row(&index) else {
                continue;
            };
            let slot = match slot_of.get(&r.root) {
                Some(slot) => *slot,
                None => {
                    slot_of.insert(r.root.clone(), buckets.len());
                    buckets.push((r.root.clone(), Vec::new()));
                    buckets.len() - 1
                }
            };
            if r.pinned.is_none() {
                buckets[slot].1.push(index);
            }
        }
        for (root, mut rows) in buckets {
            rows.sort_by_key(|index| {
                let row = row(index);
                (
                    row.map_or(usize::MAX, |row| self.need_of(row)),
                    std::cmp::Reverse(row.map_or(0, SessionRow::recency)),
                )
            });
            let folded = self.sidebar == SidebarMode::Full && self.folded.contains(&root);
            groups.push(Group {
                root: Some(root),
                rows,
                folded,
            });
        }
        crate::sidebar::refine(self, groups)
    }

    pub fn visible_rows(&self) -> Vec<usize> {
        self.groups()
            .into_iter()
            .filter(|group| !group.folded)
            .flat_map(|group| group.rows)
            .collect()
    }

    pub fn toggle_fold(&mut self, root: &str) {
        if !self.folded.remove(root) {
            self.folded.insert(root.to_owned());
        }
    }

    pub fn roots(&self) -> Vec<String> {
        let mut roots = vec![self.root.clone()];
        let mut seen = std::collections::HashSet::from([self.root.clone()]);
        for id in &self.order {
            if let Some(row) = self.sessions.get(id)
                && seen.insert(row.root.clone())
            {
                roots.push(row.root.clone());
            }
        }
        roots
    }

    pub fn split_focused_at(&mut self, direction: Direction, ratio: f32) -> Option<Vec<bool>> {
        let new_id = self.split_focused(direction)?;
        let tab = self.tabs.get_mut(self.active_tab)?;
        let path = tab.layout.split_path_of_second(new_id)?;
        tab.layout.set_ratio_at(&path, ratio);
        Some(path)
    }

    pub fn split_focused(&mut self, direction: Direction) -> Option<PaneId> {
        let ids = &mut self.pane_ids;
        let tab = self.tabs.get_mut(self.active_tab)?;
        let new_id = tab.layout.split_focused(ids, direction);
        tab.zoomed = false;
        self.panes.insert(new_id, Pane::empty_session());
        Some(new_id)
    }

    pub fn close_focused_pane(&mut self) -> Option<Pane> {
        let tab = self.tabs.get_mut(self.active_tab)?;
        let closed = tab.layout.close_focused()?;
        tab.zoomed = false;
        let pane = self.panes.remove(&closed)?;
        if let PaneContent::Child { session, child, .. } = &pane.content {
            for other in self.panes.values_mut() {
                if let PaneContent::Session {
                    session: Some(home),
                    chat: Some(chat),
                } = &mut other.content
                    && home == session
                {
                    chat.app.pin_child(child, false);
                }
            }
        }
        Some(pane)
    }

    pub fn take_asks(&mut self) -> Vec<String> {
        let waiting = self.orphan_asks.drain(..).map(|(id, _)| id);
        let held = (self.panes.values_mut().filter_map(Pane::take_ask))
            .chain(self.parked.values_mut().filter_map(|chat| chat.ask.take()));
        waiting.chain(held.map(|ask| ask.request_id)).collect()
    }

    pub fn new_tab(&mut self) {
        let (layout, first) = TileLayout::new(&mut self.pane_ids);
        self.panes.insert(first, Pane::empty_session());
        self.tabs.push(Tab {
            layout,
            zoomed: false,
            chip_terminal: None,
        });
        self.active_tab = self.tabs.len().saturating_sub(1);
    }

    pub fn select_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_tab = index;
        }
    }
}

impl ConsoleState {
    pub fn cycle_zone(&mut self) {
        match self.zone {
            Zone::Sidebar => self.focus_panes(),
            Zone::Panes if self.sidebar == SidebarMode::Hidden => self.focus_panes(),
            Zone::Panes => self.zone = Zone::Sidebar,
        }
    }

    pub fn focus_panes(&mut self) {
        self.zone = Zone::Panes;
        self.sidebar_focus = false;
    }

    pub(crate) fn cycle_sidebar(&mut self) {
        let was_hidden = self.sidebar == SidebarMode::Hidden;
        let held = self.zone == Zone::Sidebar;
        let return_focus = self.sidebar_focus;
        self.sidebar = self.sidebar.next();
        self.header = None;
        self.settle_visible();
        if self.sidebar == SidebarMode::Hidden {
            self.focus_panes();
            self.sidebar_focus = held;
        } else if was_hidden && return_focus {
            self.zone = Zone::Sidebar;
            self.sidebar_focus = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn row(id: &str, name: Option<&str>) -> SessionRow {
        SessionRow {
            id: SessionId(id.to_owned()),
            root: "/repo".to_owned(),
            status: SessionStatus::Idle,
            attached: true,
            name: name.map(str::to_owned),
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        }
    }

    /// Dies with a resumed session reprinting the title it came back with, or a first name that
    /// never prints: only a row this console saw blank prints its name in.
    #[test]
    fn only_a_row_seen_blank_prints_its_name_in() {
        let mut state = ConsoleState::new("/repo".to_owned());
        let start = Instant::now();
        let restored = row("s-old", Some("restored title"));
        state.upsert_row(restored.clone());
        state.upsert_row(row("s-new", None));
        state.tick_names(start);
        assert_eq!(state.name_shown(&restored, start), "restored title");
        assert!(
            state.name_wake(start).is_none(),
            "a stored name prints nothing"
        );

        let named = row("s-new", Some("name this chat"));
        state.upsert_row(named.clone());
        let seen = start + Duration::from_secs(1);
        state.tick_names(seen);
        assert_eq!(state.name_shown(&named, seen), "n");
        assert_eq!(
            state.name_shown(&named, seen + crate::chrome::NAME_REVEAL),
            "name this chat"
        );
        assert!(state.name_wake(seen).is_some());
        assert!(state.name_wake(seen + crate::chrome::NAME_REVEAL).is_none());
    }
}
