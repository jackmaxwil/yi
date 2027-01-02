use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event as CtEvent};
use ratatui::text::Line;
use yi_runtime::{AgentSession, ChildUpdate, SubagentHost};
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Attribution};

use crate::approval::{ApprovalView, AskChoice, AskRequest};
use crate::cell::{Cell, ToolCell, ToolStatus, TranscriptMode};
use crate::colors::Theme;
use crate::composer::Composer;
use crate::focus::set_focus;
use crate::frame::FrameScheduler;
use crate::input::handle_terminal_event;
use crate::keymap::{Keymap, default_keymap};
use crate::motion::elapsed_ms;
use crate::port::SessionPort;
use crate::transcript::{arg_summary, card_head, result_preview, text_of, user_text};
use crate::tree::TreeView;
use crate::{orb, term};
pub enum UiEvent {
    Agent(AgentEvent),
    Child { child_id: String, event: AgentEvent },
    Children(Vec<yi_runtime::ChildView>),
    ChildUpdates(Vec<ChildUpdate>),
    Ask(AskRequest),
    Reply(crate::port::Reply),
}
pub(crate) enum Bottom {
    Approval(ApprovalView, Sender<AskChoice>),
    Question(crate::question::QuestionView),
    Agents(crate::agents::AgentsPopup),
    Pick(crate::pick::AgentPick),
    Manage(Box<crate::manage::ManagePage>),
    Quota(Box<crate::quota::QuotaPage>),
    Model(Box<crate::model::ModelPopup>),
    Theme(Box<crate::theme_file::Picker>),
    Secret(crate::secret::SecretView),
}
pub type CommandSender = tokio::sync::mpsc::UnboundedSender<Command>;
pub type CommandReceiver = tokio::sync::mpsc::UnboundedReceiver<Command>;
pub fn command_channel() -> (CommandSender, CommandReceiver) {
    tokio::sync::mpsc::unbounded_channel()
}

const MIN_VIEWPORT_ROWS: u16 = 3;

pub(crate) const SPINNER_PERIOD_MS: u128 = 80;
pub(crate) const ORB_COLS: u16 = 10;
pub(crate) const ORB_ROWS: u16 = 5;
pub(crate) const ORB_PX: usize = 320;

pub(crate) type ClipRead = (
    Receiver<Result<Option<crate::clipboard::ClipImage>, String>>,
    bool,
);

pub struct App {
    pub(crate) theme: Theme,
    pub(crate) keymap: Keymap,
    pub(crate) scheduler: FrameScheduler,
    pub(crate) composer: Composer,
    pub(crate) recap: crate::recap::Recap,
    /// The completion rows the last paint drew: each rectangle and its row in the offer.
    pub(crate) assist_hits: Vec<(ratatui::layout::Rect, usize)>,
    pub(crate) bottom: Option<Bottom>,
    pub(crate) asked: Vec<crate::question::Question>,
    pub(crate) tree: Option<TreeView>,
    pub(crate) plan_tree: Option<crate::plantree::PlanTreeView>,
    pub(crate) plan_progress: Option<crate::hud::PlanProgress>,
    pub(crate) todos: Option<yi_types::todo::TodoList>,
    pub(crate) plan_rows: planrun::PlanRows,
    pub(crate) steps: crate::section::Steps,
    pub(crate) pending_commit: Vec<Line<'static>>,
    pub(crate) answer_commit: Vec<Line<'static>>,
    pub(crate) answer_start: Option<usize>,
    /// A resumed history keeps its earlier rows out of the terminal, so it opens at the last turn.
    pub(crate) resume_quiet: bool,
    /// Whether a resume lands on the last turn instead of printing every earlier row.
    pub(crate) resume_tail: bool,
    pub(crate) pending_open_tree: bool,
    pub(crate) pending_open_plan_tree: bool,
    pub(crate) pending_rewind: Option<String>,
    pub(crate) pending_new: bool,
    pub(crate) pending_editor: bool,
    pub(crate) pending_undo: bool,
    /// A slash line the event loop runs against the session (A5 dispatch).
    pub(crate) pending_command: Option<String>,
    pub(crate) pending_slash: Option<String>,
    /// Typed `/advise` lines with no reply yet, which Stop reaches while no turn runs.
    pub(crate) asks: usize,
    pub(crate) pending_clear: bool,
    pub(crate) pending_summary: Option<yi_runtime::BranchStub>,
    pub(crate) pending_stop: Option<String>,
    pub(crate) pending_focus: Option<String>,
    pub(crate) pending_open_session: Option<crate::hits::SessionAction>,
    pub(crate) clip_read: Option<ClipRead>,
    pub(crate) model_discovery: Option<Receiver<Vec<yi_types::model::Model>>>,
    pub selection: crate::model::Selection,
    pub(crate) pending_repaint: bool,
    pub(crate) answer: AnswerTrack,
    pub(crate) pending_prompt_mark: bool,
    pub(crate) pane: bool,
    pub(crate) headless: bool,
    /// §17.3: the `Yi` mark at rest and one looping pose per agent state; one orb, never two.
    pub(crate) orb: yi_orb::Orb,
    pub(crate) history: crate::history::History,
    pub(crate) reflow: crate::reflow::ReflowState,
    pub(crate) streaming: Option<AgentMessage>,
    pub(crate) live_markdown: String,
    /// Fence-open line active at `live_cut`: any slice rendered from there
    /// reopens the fence so its rows still render as code.
    pub(crate) live_reopen: Option<String>,
    /// The open html or svg fence the stream holds its commit at, and how far it was read.
    pub(crate) live_held: Option<(usize, (usize, usize))>,
    /// Syntax parse state at `live_cut`: a string or comment that spans the cut
    /// keeps one colour instead of being re-lexed from the reopened fence.
    pub(crate) live_lang: Option<crate::highlight::Lang>,
    pub(crate) live_seam: stream::Seam,
    pub(crate) live_drawn: bool,
    pub(crate) live_thought: String,
    pub(crate) live_cut: usize,
    pub(crate) live_spaced: bool,
    /// The byte of `live_thought` already committed to scrollback, the mirror of
    /// `live_cut` for reasoning.
    pub(crate) live_thought_cut: usize,
    pub(crate) live_thought_spaced: bool,
    pub(crate) live_thought_seam: stream::Seam,
    /// When the live thought first showed, for its `thinking · 12s` header and its fold.
    pub(crate) thought_since: Option<Instant>,
    /// Invariant: the tallest window the live thought has drawn, which it never drops below.
    pub(crate) thought_rows: usize,
    /// The content block the live stream starts at: a thought after prose opens a new one.
    pub(crate) segment: usize,
    pub(crate) pacing: stream::Pacing,
    pub(crate) live_tools: Vec<ToolCell>,
    pub(crate) command_cache: HashMap<String, crate::result_paint::CommandCache>,
    pub(crate) pen_command_cache: crate::result_paint::CommandCache,
    /// Finished read-only calls waiting to commit as one `Explored` cell.
    pub(crate) explored: Vec<ToolCell>,
    pub(crate) last_commit_rows: usize,
    pub(crate) last_commit_blank: bool,
    pub(crate) last_commit_rule: bool,
    pub(crate) tool_started: HashMap<String, Instant>,
    pub(crate) tasks: HashMap<String, TaskState>,
    pub(crate) task_order: Vec<String>,
    pub(crate) projection: crate::app::children::ChildProjection,
    pub(crate) pinned_children: HashSet<String>,
    /// Cards dropped by a reset or the finished-card cap: their late mail stays quiet, and the
    /// roster brings one back only running.
    pub(crate) retired_tasks: HashSet<String>,
    pub(crate) dropped_tasks: usize,
    pub(crate) steering: Vec<String>,
    pub(crate) running: bool,
    pub(crate) esc_armed_at: Option<Instant>,
    pub(crate) last_esc_at: Option<Instant>,
    pub(crate) ctrl_c_at: Option<Instant>,
    pub(crate) focused: Option<String>,
    pub(crate) reply_bound: Option<asks::ReplyTarget>,
    /// The asking child picked in agent mode: the next draft answers it without opening it.
    pub(crate) reply_pick: Option<String>,
    pub(crate) hud_hidden: bool,
    seen_turn: bool,
    /// Incident: a submitted prompt reaches the runtime thread over a channel, so the UI can
    /// look idle after Enter; a script checking only `running` opened the tree mid-write.
    pub(crate) awaited: Vec<String>,
    started_turns: u64,
    user_turns: usize,
    pub(crate) mode: TranscriptMode,
    pub(crate) kitty: bool,
    pub(crate) visuals: crate::visual::Visuals,
    pub(crate) pictures: crate::picture::Pictures,
    pub(crate) title_cover: bool,
    pub(crate) orb_slot: Option<(u16, u16)>,
    /// Where the picker's first model row sits, set by the last paint; the logo slot column.
    pub(crate) logo_rows: Option<(u16, u16)>,
    pub(crate) bottom_rect: Option<ratatui::layout::Rect>,
    pub(crate) card_at: Option<(u16, u16)>,
    pub(crate) orb_placement: Option<(u16, u16)>,
    /// Incident: a resize reflows the text a kitty placement scrolls with, but
    /// [`crate::terminal::Terminal::resize_viewport`] reports only viewport-rect moves.
    orb_stale: bool,
    base_title: String,
    shown_title: String,
    pub(crate) started_at: Instant,
    pub(crate) clock: crate::motion::Clock,
    pub(crate) quit: bool,
    pub(crate) options: TuiOptions,
    pub(crate) branch: Option<String>,
    pub(crate) dirty: Arc<crate::port::Dirty>,
    pub(crate) landing: Option<yi_types::lane::Landing>,
    /// When the landing last arrived; the row's age is this clock, not a wire field.
    pub(crate) landing_at: Option<Instant>,
    pub(crate) context_used: u64,
    pub(crate) spent: crate::status::Money,
    pub(crate) gauge: Arc<crate::quota::Gauge>,
    /// What the session read, for the status row's cache rate beside the cost it explains.
    pub(crate) session_tokens: crate::status::TokenTally,
    turn_started: Instant,
    turn_tools: u64,
    pub(crate) last_tool: Option<String>,
    pub(crate) armed_wait: bool,
    pub(crate) wait: Option<(yi_types::event::Wait, Instant)>,
    pub(crate) claims: Vec<yi_types::todo::Claim>,
    claims_before: Vec<String>,
    turn_kinds: Vec<(&'static str, u32)>,
    model_ms: u64,
    model_since: Option<Instant>,
    pub(crate) pen: Option<crate::pen::Pen>,
    turn_tokens: crate::status::TokenTally,
    /// Requests seen; past the first one a read is expected, so the footer shows `0% cached`.
    pub(crate) requests: u64,
    turn_spent: crate::status::Money,
    pub(crate) width: usize,
    pub(crate) rows: usize,
    pub(crate) pane_hold: Option<((usize, usize), TranscriptMode, usize, usize)>,
    pub(crate) pane_follow: Option<((usize, usize), TranscriptMode, usize, usize)>,
    pub(crate) follow: yi_types::config::FollowMode,
    pub(crate) pane_rows: PaneRows,
    /// Where the pointer last stood: the row under it lights when its cell can open.
    pub(crate) hover: Option<(u16, u16)>,
    pub(crate) hover_child: Option<String>,
    pub(crate) hover_close: bool,
    pub(crate) close_rect: Option<ratatui::layout::Rect>,
}

mod asks;
mod assist;
mod bridge;
mod children;
mod command;
mod footer;
pub use children::TaskState;
pub use command::Command;
mod clock;
mod pane;
pub(crate) mod planrun;
pub(crate) use crate::transcript::AnswerTrack;
pub(crate) use pane::PaneRows;
mod commit;
mod options;
pub(crate) mod projection;
mod steps;
mod stream;
mod working;

pub use crate::frame::next_spinner_wake;
pub(crate) use asks::custom_cell;
pub(crate) use bridge::spawn_runtime_bridge;
pub use bridge::{forward, submit};
pub use options::TuiOptions;

impl App {
    pub fn new(options: TuiOptions, theme: Theme, keymap: Keymap, width: usize) -> Self {
        let follow = options.follow;
        let mut app = Self {
            theme,
            keymap,
            scheduler: FrameScheduler::default(),
            composer: Composer::default(),
            recap: crate::recap::Recap::default(),
            assist_hits: Vec::new(),
            bottom: None,
            tree: None,
            plan_tree: None,
            plan_progress: None,
            todos: None,
            plan_rows: planrun::PlanRows::default(),
            steps: crate::section::Steps::default(),
            pending_commit: Vec::new(),
            answer_commit: Vec::new(),
            answer_start: None,
            pending_open_tree: false,
            pending_open_plan_tree: false,
            pending_rewind: None,
            pending_new: false,
            pending_editor: false,
            pending_undo: false,
            pending_command: None,
            pending_slash: None,
            asks: 0,
            pending_clear: false,
            pending_summary: None,
            pending_stop: None,
            pending_focus: None,
            pending_open_session: None,
            clip_read: None,
            model_discovery: None,
            selection: crate::model::Selection::new(options.model.clone()),
            pending_repaint: false,
            answer: AnswerTrack::default(),
            pending_prompt_mark: false,
            pane: false,
            headless: false,
            resume_quiet: false,
            resume_tail: false,
            orb: yi_orb::Orb::default(),
            history: crate::history::History::default(),
            reflow: crate::reflow::ReflowState::default(),
            streaming: None,
            live_markdown: String::new(),
            live_reopen: None,
            live_held: None,
            live_lang: None,
            live_seam: stream::Seam::default(),
            live_drawn: false,
            live_spaced: true,
            live_thought: String::new(),
            live_cut: 0,
            live_thought_cut: 0,
            thought_since: None,
            thought_rows: 0,
            live_thought_spaced: false,
            live_thought_seam: stream::Seam::default(),
            segment: 0,
            pacing: stream::Pacing::new(options.pace),
            live_tools: Vec::new(),
            command_cache: HashMap::new(),
            pen_command_cache: crate::result_paint::CommandCache::default(),
            explored: Vec::new(),
            last_commit_rows: 0,
            last_commit_blank: false,
            last_commit_rule: false,
            tool_started: HashMap::new(),
            tasks: HashMap::new(),
            task_order: Vec::new(),
            pinned_children: HashSet::new(),
            projection: crate::app::children::ChildProjection::default(),
            retired_tasks: HashSet::new(),
            dropped_tasks: 0,
            steering: Vec::new(),
            running: false,
            esc_armed_at: None,
            last_esc_at: None,
            ctrl_c_at: None,
            focused: None,
            reply_bound: None,
            reply_pick: None,
            asked: Vec::new(),
            hud_hidden: false,
            seen_turn: false,
            awaited: Vec::new(),
            started_turns: 0,
            user_turns: 0,
            mode: TranscriptMode::default(),
            kitty: false,
            visuals: Default::default(),
            pictures: Default::default(),
            title_cover: false,
            orb_slot: None,
            logo_rows: None,
            bottom_rect: None,
            card_at: None,
            orb_placement: None,
            orb_stale: false,
            base_title: String::new(),
            shown_title: String::new(),
            started_at: Instant::now(),
            clock: crate::motion::Clock::Real,
            quit: false,
            options,
            branch: None,
            dirty: Arc::default(),
            landing: None,
            landing_at: None,
            context_used: 0,
            spent: crate::status::Money::default(),
            gauge: Arc::default(),
            session_tokens: crate::status::TokenTally::default(),
            turn_started: Instant::now(),
            turn_tools: 0,
            last_tool: None,
            armed_wait: false,
            wait: None,
            claims: Vec::new(),
            claims_before: Vec::new(),
            turn_kinds: Vec::new(),
            model_ms: 0,
            model_since: None,
            pen: None,
            turn_tokens: crate::status::TokenTally::default(),
            requests: 0,
            turn_spent: crate::status::Money::default(),
            width,
            rows: 24,
            pane_hold: None,
            pane_follow: None,
            follow,
            pane_rows: PaneRows::default(),
            hover: None,
            hover_child: None,
            hover_close: false,
            close_rect: None,
        };
        app.set_assist(crate::assist::Assist::native(app.options.assist.clone()));
        app.branch = crate::port::git_branch(&app.options.cwd);
        app.scheduler.request();
        app
    }

    pub(crate) fn mark_headless(&mut self) {
        self.headless = true;
    }
    pub fn take_commits(&mut self) -> Vec<Line<'static>> {
        self.flush_answer_commit();
        std::mem::take(&mut self.pending_commit)
    }
    pub(crate) fn drain_commits(&mut self) -> Vec<Line<'static>> {
        if self.headless || self.pane {
            self.flush_answer_commit();
        }
        std::mem::take(&mut self.pending_commit)
    }

    pub fn focused(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    pub fn set_rows(&mut self, rows: usize) {
        if rows != self.rows {
            self.thought_rows = 0;
        }
        self.rows = rows;
        self.theme.rows = rows;
    }

    pub fn set_width(&mut self, width: usize) {
        self.width = width;
    }

    pub fn set_kitty(&mut self, kitty: bool) {
        self.kitty = kitty;
        self.theme.pictures = kitty;
    }

    pub fn composer_text(&self) -> String {
        self.composer.text()
    }

    pub fn open_editor(&mut self) {
        self.pending_editor = true;
    }

    pub fn is_quit(&self) -> bool {
        self.quit
    }

    pub(crate) fn note_submission(&mut self, text: &str) {
        self.awaited.push(text.to_owned());
    }

    pub(crate) fn handle_event(
        &mut self,
        cmd_tx: &tokio::sync::mpsc::UnboundedSender<Command>,
        ct_event: CtEvent,
    ) {
        handle_terminal_event(self, cmd_tx, ct_event);
    }

    pub(crate) fn content_width(&self) -> usize {
        self.width.saturating_sub(2)
    }

    /// The mode decides how every cell renders, including those above the viewport, so the
    /// change repaints them rather than reaching only cells committed after it.
    pub fn cycle_mode(&mut self) {
        self.mode = self.mode.next();
        self.pending_repaint = true;
        self.scheduler.request();
    }

    pub(crate) fn mark_orb_stale(&mut self) {
        self.orb_stale = true;
    }

    pub fn take_orb_stale(&mut self) -> bool {
        std::mem::take(&mut self.orb_stale)
    }

    fn note_context(&mut self, message: &AgentMessage) {
        if let AgentMessage::Assistant { .. } = message {
            if let Some(tokens) = yi_runtime::reply_tokens(message) {
                self.context_used = tokens.0;
            }
            self.branch = crate::port::git_branch(&self.options.cwd);
        }
    }

    pub(crate) fn seed_context(&mut self, entries: &[yi_types::entry::Entry]) {
        let last = entries.iter().rev().find_map(|entry| match entry {
            yi_types::entry::Entry::Message { message, .. } => yi_runtime::reply_tokens(message),
            _ => None,
        });
        if let Some(tokens) = last {
            self.context_used = tokens.0;
        }
    }

    pub(crate) fn open_user_turn(&mut self) {
        self.settle_wake();
        self.flush_answer_commit();
        self.answer.seal();
        if self.user_turns > 0 {
            self.commit_cell(&Cell::Divider);
        }
        self.user_turns += 1;
    }

    pub fn take_pending_clear(&mut self) -> bool {
        std::mem::take(&mut self.pending_clear)
    }

    pub fn take_quit(&mut self) -> bool {
        std::mem::take(&mut self.quit)
    }

    pub fn bottom_open(&self) -> bool {
        self.bottom.is_some() || self.composer.assist_open()
    }

    pub fn set_session_name(&mut self, name: String) {
        self.options.session_name = name;
        self.scheduler.request();
    }

    pub fn set_context_window(&mut self, size: u64) {
        self.options.context_window = size;
    }

    pub fn mode(&self) -> TranscriptMode {
        self.mode
    }

    pub fn take_pending_repaint(&mut self) -> bool {
        std::mem::take(&mut self.pending_repaint)
    }

    /// The call id is the only handle a permission event carries.
    fn set_awaiting(&mut self, tool_call_id: &str, status: ToolStatus) {
        if let Some(cell) = self
            .live_tools
            .iter_mut()
            .find(|tool| tool.call_id == tool_call_id)
        {
            cell.status = status;
            self.scheduler.request();
        }
    }

    pub(crate) fn retain(&mut self, cell: Cell) {
        self.history.retain(cell);
    }

    /// The source of transcript cell `index`, for rows a drag read before they scrolled away.
    pub fn cell_source(&self, index: usize) -> Option<&str> {
        self.history.source(index)
    }

    /// The transcript's prompts, answers and thoughts, oldest first; tool cells have no source.
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        (0..self.history.len()).filter_map(|index| self.history.source(index))
    }

    pub fn reflowed(&self, rows: usize) -> Vec<Line<'static>> {
        self.history
            .lines(self.content_width(), &self.theme, self.mode, rows)
            .0
    }

    pub fn cwd(&self) -> &str {
        &self.options.cwd
    }

    /// Changed, or its spinner stepped, since the last call: a host loop repaints on this.
    pub fn take_redraw(&mut self, last_phase: &mut usize) -> bool {
        let phase = self.spinner_phase();
        let stepped = self.running && phase != *last_phase;
        *last_phase = phase;
        self.scheduler.take_request() || stepped
    }

    pub fn reduce_agent(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::AgentStart => self.start_turn(),
            AgentEvent::AgentEnd { reason, .. } => {
                self.release_thought();
                if matches!(reason, Some(yi_types::event::RunEnd::Stop)) {
                    self.composer.suggest.arm(self.clock.now());
                    self.recap.arm(self.clock.now());
                }
                self.running = false;
                self.gauge.invalidate();
                self.wait = None;
                self.pen = None;
                self.esc_armed_at = None;
                self.steering.clear();
                self.live_tools.clear();
                self.command_cache.clear();
                self.pen_command_cache = crate::result_paint::CommandCache::default();
                self.flush_explored();
                self.commit_turn_footer();
                self.settle_wake();
                self.open_questions();
                self.scheduler.request();
            }
            AgentEvent::MessageStart { message } => {
                if let AgentMessage::Assistant { .. } = &message {
                    self.model_since = Some(self.clock.now());
                    self.segment = 0;
                    let repeated = self.answer.open_live();
                    self.take_back(&repeated);
                    return self.streaming = Some(message);
                }
                let attribution = message.attribution();
                let AgentMessage::User { content, .. } = message else {
                    return;
                };
                let text = user_text(&content);
                match attribution {
                    Attribution::Unproven | Attribution::Host(_) => {
                        projection::host_message(self, &attribution, &text);
                    }
                    Attribution::User | Attribution::Task => {
                        if let Some(at) = self.steering.iter().position(|queued| *queued == text) {
                            self.steering.remove(at);
                        }
                        if let Some(at) = self.awaited.iter().position(|sent| *sent == text) {
                            self.awaited.remove(at);
                        }
                        self.open_user_turn();
                        let mut focus = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        if focus.chars().count() > 40 {
                            focus = focus.chars().take(39).collect::<String>() + "…";
                        }
                        if !focus.is_empty() {
                            self.base_title = focus;
                        }
                        self.commit_cell(&Cell::User { text });
                    }
                }
            }
            AgentEvent::MessageUpdate {
                assistant_message_event,
            } => {
                if matches!(self.wait, Some((yi_types::event::Wait::Retry { .. }, _))) {
                    self.wait = None;
                }
                self.fold_stream(&assistant_message_event);
            }
            AgentEvent::Wait { wait } => {
                if let Some(warning) = wait.as_ref().and_then(yi_types::event::Wait::warning) {
                    let text = warning.trim_start_matches("Warning:").trim().to_owned();
                    self.commit_cell(&crate::callout::said("kernel", text));
                }
                self.wait = wait.map(|wait| (wait, self.clock.now()));
                self.scheduler.request();
            }
            AgentEvent::MessageEnd { message } => {
                self.streaming = None;
                self.pen = None;
                if let Some(since) = self.model_since.take() {
                    let ms = elapsed_ms(since, self.clock.now());
                    self.model_ms = self.model_ms.saturating_add(ms);
                }
                if matches!(self.wait, Some((yi_types::event::Wait::Retry { .. }, _))) {
                    self.wait = None;
                }
                self.note_context(&message);
                self.reduce_message_end(&message);
                self.answer.close_message(&message);
            }
            AgentEvent::TurnStart => self.answer.turn(),
            AgentEvent::ChildUpdate { update } => self.reduce_child_update(&update),
            AgentEvent::LandingState { landing } => {
                self.landing = Some(landing);
                self.landing_at = Some(self.clock.now());
            }
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                self.note_question(&tool_name, &args);
                self.armed_wait = false;
                if tool_name == crate::transcript::ANSWER_TOOL {
                    return;
                }
                self.tool_started
                    .insert(tool_call_id.clone(), self.clock.now());
                let mut details = crate::waitcard::called(&self.history, &tool_name, &args);
                crate::links::name_targets(&mut details, &tool_name, &args, self.cwd());
                self.live_tools.push(ToolCell {
                    name: tool_name.clone(),
                    call_id: tool_call_id.clone(),
                    status: ToolStatus::Running,
                    summary: card_head(&tool_name, &args),
                    digest: None,
                    preview: Vec::new(),
                    elapsed_ms: 0,
                    calls: 1,
                    // The result carries the source too, but a running cell has
                    // no result yet and its head is built from the same record.
                    details,
                    pictures: Vec::new(),
                });
                self.scheduler.request();
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                self.tool_ended(tool_call_id, tool_name, &result, is_error);
            }
            // The waiting call is coloured, not only the prompt, so the row
            // the user is being asked about says so in place.
            AgentEvent::PermissionRequested { tool_call_id, .. } => {
                self.set_awaiting(&tool_call_id, ToolStatus::Awaiting);
            }
            AgentEvent::PermissionResolved { tool_call_id, .. } => {
                self.set_awaiting(&tool_call_id, ToolStatus::Running);
                self.expire_approval(&tool_call_id);
            }
            _ => {}
        }
    }

    pub fn reduce_child(&mut self, child_id: &str, event: AgentEvent) {
        if stream::fold_child(&mut self.tasks, child_id, &event) {
            self.scheduler.request();
        }
        if let AgentEvent::ToolExecutionStart {
            tool_name, args, ..
        } = &event
            && let Some(state) = self.tasks.get_mut(child_id)
        {
            let summary = arg_summary(tool_name, args, false);
            state.cell.last_tool = Some(if summary.is_empty() {
                tool_name.clone()
            } else {
                format!("{tool_name} {summary}")
            });
            self.scheduler.request();
        }
        if self.focused.as_deref() != Some(child_id) {
            if let AgentEvent::MessageEnd { message } = &event
                && let AgentMessage::Assistant { usage, .. } = message
            {
                self.spent.record(usage);
                self.session_tokens.record(usage);
            }
            return;
        }
        match event {
            AgentEvent::MessageStart {
                message:
                    AgentMessage::User {
                        content,
                        attribution,
                        ..
                    },
            } => self.commit_cell(&crate::port::user_cell(
                &self.history,
                user_text(&content),
                attribution == yi_types::message::Attribution::User,
                &attribution,
            )),
            AgentEvent::MessageEnd { message } => self.reduce_child_end(&message),
            AgentEvent::ToolExecutionEnd {
                tool_name,
                result,
                is_error,
                ..
            } => {
                let text = text_of(&result.content);
                let cell = Cell::Tool(ToolCell {
                    name: tool_name.clone(),
                    call_id: String::new(),
                    status: ToolStatus::Done,
                    summary: ToolCell::summary_of(&tool_name, ""),
                    digest: ToolCell::digest_of(
                        &tool_name,
                        &text,
                        &result.details,
                        yi_types::event::shown_failed(is_error, &result.details),
                    ),
                    preview: result_preview(&text, &result.details),
                    elapsed_ms: 0,
                    calls: 1,
                    details: result.details.clone(),
                    pictures: Vec::new(),
                });
                self.commit_cell(&cell);
            }
            _ => {}
        }
    }
    fn start_turn(&mut self) {
        self.composer.suggest.cancel();
        self.recap.cancel();
        self.answer.start_run();
        self.running = true;
        self.seen_turn = true;
        self.started_turns = self.started_turns.saturating_add(1);
        self.esc_armed_at = None;
        self.turn_started = self.clock.now();
        self.turn_tools = 0;
        self.turn_kinds.clear();
        self.claims_before = self
            .claims
            .iter()
            .map(|claim| claim.label.clone())
            .collect();
        self.model_ms = 0;
        self.model_since = None;
        self.last_tool = None;
        self.armed_wait = false;
        self.turn_tokens = crate::status::TokenTally::default();
        self.turn_spent = crate::status::Money::default();
    }

    pub fn set_focus(&mut self, target: Option<String>) {
        set_focus(self, target);
    }
}

/// §17.3 drain-then-draw loop, synchronous: the tokio runtime is on its own thread.
pub fn run_tui(
    runtime: tokio::runtime::Runtime,
    session: Arc<AgentSession>,
    host: Arc<SubagentHost>,
    ask_rx: Receiver<AskRequest>,
    options: TuiOptions,
    (control, stop): (Option<crate::drive::Control>, &yi_runtime::stop::Stop),
    theme: Option<&yi_types::config::ThemeConfig>,
) -> i32 {
    crate::highlight::prewarm();
    let notice = options.start_notice.clone();
    let bridge = spawn_runtime_bridge(
        runtime,
        &session,
        &host,
        ask_rx,
        Duration::from_millis(300),
        notice,
    );
    let (ui_rx, cmd_tx, runtime_thread) = match bridge {
        Ok(bridge) => bridge,
        Err(code) => return code,
    };
    let code = on_screen((&ui_rx, &cmd_tx), session, options, control, theme, stop);
    let _ = cmd_tx.send(Command::Shutdown);
    yi_runtime::stop::join_within(runtime_thread, bridge::QUIT_LIMIT);
    code
}

fn on_screen(
    (ui_rx, cmd_tx): (
        &Receiver<UiEvent>,
        &tokio::sync::mpsc::UnboundedSender<Command>,
    ),
    mut port: Arc<AgentSession>,
    options: TuiOptions,
    mut control: Option<crate::drive::Control>,
    theme: Option<&yi_types::config::ThemeConfig>,
    stop: &yi_runtime::stop::Stop,
) -> i32 {
    let mut writer = match term::terminal_writer() {
        Ok(writer) => writer,
        Err(error) => {
            eprintln!("error: no terminal available: {error}");
            return 1;
        }
    };
    let guard = match term::TerminalGuard::new(&mut writer) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("error: failed to enter raw mode: {error}");
            return 1;
        }
    };
    let restore = || term::restore_terminal(&mut std::io::stdout());
    term::restore_on_panic(restore);
    stop.attend(restore);
    let (cols, rows) = ratatui::crossterm::terminal::size().unwrap_or((80, 24));
    let height = MIN_VIEWPORT_ROWS.min(rows.saturating_sub(1)).max(1);
    let theme = crate::theme_file::startup(theme);
    let mut terminal = match term::build_terminal(writer, height, theme.tier) {
        Ok(terminal) => terminal,
        Err(error) => {
            eprintln!("error: failed to build terminal: {error}");
            return 1;
        }
    };

    let mut keymap = default_keymap();
    let overrides: Vec<(&str, &str)> = options
        .keys
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if let Err(error) = keymap.apply_overrides(overrides) {
        eprintln!("warning: keys config: {error}");
    }

    let mut app = App::new(options, theme, keymap, usize::from(cols));
    app.set_rows(usize::from(rows));
    app.resume_tail = true;
    app.kitty = yi_orb::kitty::supported();
    app.theme.visuals = app.kitty && crate::visual::engine_ready();

    app.load_history(&mut port);
    if let Some(prompt) = app.options.initial_prompt.clone() {
        app.note_submission(&prompt);
        let _ = cmd_tx.send(Command::Prompt(prompt));
    }

    let mut images = orb::Images::default();
    let mut last_spinner_phase = usize::MAX;
    let mut mouse_captured = false;
    let mut over = None;
    while !app.quit && over.is_none() {
        let timeout = app
            .scheduler
            .poll_timeout(Instant::now())
            .min(
                app.reveal_wake()
                    .min(app.assist_wake())
                    .min(app.suggest_wake())
                    .min(app.recap_wake())
                    .min(app.expiry_wake()),
            )
            .min(
                control
                    .as_ref()
                    .map_or(Duration::MAX, |_| crate::drive::CONTROL_POLL),
            );
        let animating = app.animating();
        let orb_moving =
            app.kitty && app.orb_placement.is_some() && !app.orb.at_rest(app.orb_state());
        let mut timeout = if orb_moving {
            timeout.min(images.orb.wake())
        } else if animating {
            timeout.min(next_spinner_wake(app.started_at.elapsed().as_millis()))
        } else {
            timeout
        };
        // §17.3: the reflow deadline is the only thing firing after a drag stops, and a settled
        // terminal sends no events, so without a wake the rebuild waits for a keypress.
        if let Some(deadline) = app.reflow.pending_until() {
            let now = Instant::now();
            if now >= deadline {
                app.scheduler.request();
            } else {
                timeout = timeout.min(deadline.saturating_duration_since(now));
            }
        }
        // Invariant: crossterm reads a terminal that hung up forever, so the wait is not its own.
        let _typed_or_due = yi_runtime::stop::wait_stdin(timeout);
        over = stop.screen_over();
        while over.is_none() && event::poll(Duration::ZERO).unwrap_or(false) {
            match event::read() {
                Ok(ct_event) => handle_terminal_event(&mut app, cmd_tx, ct_event),
                Err(_) => break,
            }
        }
        crate::port::tick(&mut app, &mut port, ui_rx, cmd_tx);
        crate::drive::serve_solo(&mut control, &mut app, &mut port, ui_rx, cmd_tx);
        // A blanket request drew every turn at the 16 ms ceiling: five frames per spinner
        // step, four identical. Tokens dirty their own frame; only animation needs a timer.
        let phase = app.spinner_phase();
        if animating && phase != last_spinner_phase {
            last_spinner_phase = phase;
            app.scheduler.request();
        }
        crate::editor::process_pending_editor(&mut app, &mut terminal, true);
        crate::render::step_frame(&mut app, &mut terminal, Some(&port), &mut images);
        let want_mouse = app.bottom_open() || app.has_actions();
        if want_mouse != mouse_captured {
            crate::term::set_mouse_capture(terminal.backend_mut(), want_mouse);
            mouse_captured = want_mouse;
        }
    }
    if mouse_captured {
        crate::term::set_mouse_capture(terminal.backend_mut(), false);
    }
    crate::logos::delete_all(terminal.backend_mut(), &mut images.logos);

    if images.orb.shown {
        let _ = yi_orb::kitty::delete(terminal.backend_mut());
    }
    drop(terminal);
    drop(guard);
    over.unwrap_or(0)
}
