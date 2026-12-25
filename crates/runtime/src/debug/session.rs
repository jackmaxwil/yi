//! The debugger's state, stepped by what people ask and by what the adapter says.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::dap::{self, Message, body};
use yi_types::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugLaunch, DebugLine, DebugRole, DebugState,
    DebugStatus, DebugWatch, MAX_LINES,
};

use super::breaks::Mark;
use super::launch::{self, Plan, Refused, Site, Speaks, Tools};
use super::link::{Conn, Input, Named, Process};
use super::marks::{Maps, Marks, Texts};
use super::protocol::{frame, request, response};
use super::variables::{Asks, Variables};
use super::{Place, Tell};
use crate::draft::kept;
use crate::file_cache::Stamp;

mod stop;

/// How long an adapter a person stopped has to leave before it is killed.
const GRACE: Duration = Duration::from_secs(3);
/// Characters of the adapter's text kept in one cell or line.
pub(super) const MAX_CELL: usize = 2000;
/// The least time between two notices, and the longest a stop waits to be told whole.
const PACE: Duration = Duration::from_millis(50);
const WHOLE: Duration = Duration::from_millis(250);
/// Bytes of output told in a millisecond: a program that never stops talking is told of in larger
/// notices further apart, which lose no line that is kept.
const TOLD: u64 = 100;
/// The longest a notice of output waits after the one before it, however large that was.
const REST: Duration = Duration::from_secs(1);

/// How long more output waits after a notice of `bytes`.
fn rest(bytes: usize) -> Duration {
    let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
    Duration::from_millis(bytes / TOLD).clamp(PACE, REST)
}

/// `text` as shown: what is over [`MAX_CELL`] is cut, and the cut says so.
pub(super) fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_CELL {
        return text.to_owned();
    }
    let kept: String = text.chars().take(MAX_CELL).collect();
    format!(
        "{kept} [… {MAX_CELL} of {count} characters (MAX_CELL {MAX_CELL}); evaluate a part of it to read on]"
    )
}

/// A breakpoint nobody keeps, and the text its line counts in.
pub(super) type Once = Box<(Breakpoint, Option<Arc<str>>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Goal {
    /// `stop` is a line this one run stops at, kept by nobody.
    Launch(DebugLaunch, Option<Once>),
    Attach(u32),
}

/// What an answer is for, kept by the request's `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Pending {
    Initialize,
    Start,
    /// Each breakpoint sent, by its own number.
    Breakpoints(Vec<u64>),
    Configured,
    /// The threads of a connection that stopped at this one.
    Threads(Option<u64>),
    /// The threads of a running program, to pause one.
    Pausing,
    Stack(u64),
    MoreFrames,
    Scopes(u32),
    Variables(u32, Asks),
    Watch(u64),
    Eval,
    /// A move of a program that was paused so, which it still is when the adapter refuses.
    Resume(dap::Stopped),
    Pause,
    Disconnect,
}

impl Pending {
    /// Whether what a stop shows still waits on this answer.
    fn shows(&self) -> bool {
        matches!(
            self,
            Self::Threads(_)
                | Self::Stack(_)
                | Self::MoreFrames
                | Self::Scopes(_)
                | Self::Variables(..)
                | Self::Watch(_)
        )
    }
}

struct Waiting {
    what: Pending,
    command: &'static str,
    conn: u32,
    since: Instant,
    late: bool,
}

/// One session with the adapter: a launch has one, and a server adds one for each process.
pub(super) struct Session {
    link: Conn,
    start: (String, Value),
    pub(super) can: dap::Capabilities,
    pub(super) configured: bool,
    paused: Option<u64>,
    threads: Vec<dap::Thread>,
    /// It may lead a group of its own, which the end of the adapter's does not reach.
    program: Option<Named>,
}

pub(super) struct Debugger {
    pub(super) place: Place,
    tools: Tools,
    tell: Tell,
    inputs: SyncSender<Input>,
    /// Counts the starts, so a late word from one that ended is not taken for the next one's.
    run: u32,
    cancel: Arc<AtomicBool>,
    pub(super) plan: Option<Plan>,
    process: Option<Process>,
    pub(super) sessions: BTreeMap<u32, Session>,
    /// The first connection, whose end is the run's, and the one shown.
    root: u32,
    focus: u32,
    next_conn: u32,
    seq: u64,
    pending: BTreeMap<u64, Waiting>,
    pub(super) goal: Option<Goal>,
    /// When the adapter is killed, once it was asked to end; and what starts then.
    stopping: Option<Instant>,
    next: Option<Goal>,
    pub(super) marks: Marks,
    pub(super) marks_seen: Option<Stamp>,
    pub(super) held: Vec<Mark>,
    pub(super) next_mark: u64,
    pub(super) texts: Texts,
    pub(super) maps: Maps,
    /// The text of each file this run was started from; none for one written since.
    pub(super) launched: HashMap<String, Option<Arc<str>>>,
    /// The adapter's number for each frame, and its line in the launched text.
    pub(super) frame_ids: Vec<(u64, u64)>,
    variables: Variables,
    /// Each asked-for set of variables, so an answer about a frame left behind is dropped.
    shown: u32,
    next_watch: u64,
    pub(super) state: DebugState,
    lines: VecDeque<DebugLine>,
    next_line: u64,
    /// The last line, when what printed it has not ended it yet.
    unfinished: Option<(DebugRole, String)>,
    told: (u64, u64),
    told_at: Option<Instant>,
    /// How long the output told last keeps more of it waiting.
    rests: Duration,
    stopped_at: Option<Instant>,
}

impl Debugger {
    pub(super) fn new(place: Place, tools: Tools, tell: Tell, inputs: SyncSender<Input>) -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        // Past the last one made here whatever the clock did, and unlike an earlier worker's.
        let now = yi_session::now_ms();
        let next = |made: u64| made.saturating_add(1).max(now);
        let made = MADE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |made| {
            Some(next(made))
        });
        let marks = Marks::new(&place.home, &place.project, &place.root);
        let root = place.root.to_string_lossy().into_owned();
        let mut debugger = Self {
            place,
            tools,
            tell,
            inputs,
            run: 0,
            cancel: Arc::default(),
            plan: None,
            process: None,
            sessions: BTreeMap::new(),
            root: 0,
            focus: 0,
            next_conn: 0,
            seq: 0,
            pending: BTreeMap::new(),
            goal: None,
            stopping: None,
            next: None,
            marks,
            marks_seen: None,
            held: Vec::new(),
            next_mark: 0,
            texts: Texts::default(),
            maps: Maps::default(),
            launched: HashMap::new(),
            frame_ids: Vec::new(),
            variables: Variables::default(),
            shown: 0,
            next_watch: 0,
            state: DebugState {
                began: next(made.unwrap_or_default()),
                root,
                ..DebugState::default()
            },
            lines: VecDeque::new(),
            next_line: 0,
            unfinished: None,
            told: (0, 0),
            told_at: None,
            rests: PACE,
            stopped_at: None,
        };
        debugger.look_at_marks();
        debugger
    }

    /// The state to change, counted as one more change of it.
    pub(super) fn change(&mut self) -> &mut DebugState {
        self.state.rev = self.state.rev.saturating_add(1);
        &mut self.state
    }

    fn say(&mut self, role: DebugRole, text: &str) {
        self.unfinished = None;
        self.next_line = self.next_line.saturating_add(1);
        self.lines.push_back(DebugLine {
            n: self.next_line,
            role,
            text: clip(text),
        });
        while self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
    }

    /// Writes what a program printed, which comes in pieces: one that goes on with an unfinished
    /// line is told again under the same number.
    fn output(&mut self, role: &DebugRole, text: &str) {
        for piece in text.split_inclusive('\n') {
            let ended = piece.ends_with('\n');
            let piece = piece.trim_end_matches(['\n', '\r']);
            let goes_on = |(held, text): &(DebugRole, String)| {
                held == role && text.chars().count() < MAX_CELL
            };
            let mut whole = String::new();
            match self.unfinished.take().filter(goes_on) {
                Some((_, held)) => {
                    whole = held;
                    whole.push_str(piece);
                    if let Some(line) = self.lines.back_mut() {
                        line.text = clip(&whole);
                    }
                    self.told.1 = self.told.1.min(self.next_line.saturating_sub(1));
                }
                None if piece.trim().is_empty() => continue,
                None => {
                    self.say(role.clone(), piece);
                    piece.clone_into(&mut whole);
                }
            }
            self.unfinished = (!ended).then(|| (role.clone(), whole));
        }
    }

    pub(super) fn wrong(&mut self, text: &str) {
        self.say(DebugRole::Error, text);
    }

    fn loading(&self) -> bool {
        (self.pending.values()).any(|waiting| waiting.what.shows() && !waiting.late)
    }

    /// Everything as it stands, with the output lines past `after`.
    pub(super) fn whole(&mut self, after: u64) -> AcpDebugChanged {
        self.state.loading = self.loading();
        AcpDebugChanged {
            state: Some(Box::new(self.state.clone())),
            lines: self
                .lines
                .iter()
                .filter(|line| line.n > after)
                .cloned()
                .collect(),
            ..AcpDebugChanged::default()
        }
    }

    pub(super) fn live(&self) -> bool {
        self.state.status.live()
    }

    /// No adapter runs and none is about to.
    pub(super) fn idle(&self) -> bool {
        self.process.is_none() && !self.live()
    }

    /// When the next notice is due; none while there is nothing to tell.
    pub(super) fn due(&self) -> Option<Instant> {
        if self.told == (self.state.rev, self.next_line) {
            return None;
        }
        let pace = match self.told.0 == self.state.rev {
            true => self.rests,
            false => PACE,
        };
        let paced = self.told_at.and_then(|at| at.checked_add(pace));
        let held =
            (self.stopped_at.filter(|_| self.loading())).and_then(|at| at.checked_add(WHOLE));
        Some(paced.max(held).unwrap_or_else(Instant::now))
    }

    pub(super) fn publish(&mut self) {
        let mut changed = self.whole(self.told.1);
        if self.told.0 == self.state.rev {
            changed.state = None;
        }
        self.told = (self.state.rev, self.next_line);
        self.told_at = Some(Instant::now());
        self.rests = rest(changed.lines.iter().map(|line| line.text.len()).sum());
        (self.tell)(changed);
    }

    pub(super) fn ask(&mut self, ask: DebugAsk, stop: Option<(String, u64)>) {
        match ask {
            DebugAsk::Look => {}
            DebugAsk::Launch(launch) => {
                let stop = stop.map(|stop| self.once(stop));
                self.begin(Goal::Launch(launch, stop));
            }
            DebugAsk::Attach { pid } => self.begin(Goal::Attach(pid)),
            DebugAsk::Continue => self.resume("continue"),
            DebugAsk::Over => self.resume("next"),
            DebugAsk::Into => self.resume("stepIn"),
            DebugAsk::Out => self.resume("stepOut"),
            DebugAsk::Pause => self.pause(),
            DebugAsk::Restart => match self.goal.clone() {
                Some(goal) => self.begin(goal),
                None => self.wrong("nothing to restart"),
            },
            DebugAsk::Stop => {
                self.next = None;
                self.stop();
            }
            DebugAsk::Thread { id } => self.show_thread(&id),
            DebugAsk::Frame { n } => self.show_frame(n),
            DebugAsk::Frames => self.more_frames(),
            DebugAsk::Break(mark) => self.set_mark(mark),
            DebugAsk::Unbreak { path, line } => self.clear_mark(&path, line),
            DebugAsk::Watch { expression, n } => self.watch(expression.trim(), n),
            DebugAsk::Unwatch { n } => self.change().watches.retain(|watch| watch.n != n),
            DebugAsk::Eval { text } => self.eval(&text),
            DebugAsk::Expand { id } => {
                if let Some((asks, args)) = self.variables.open(&id) {
                    let shown = self.shown;
                    self.send(
                        self.focus,
                        "variables",
                        args,
                        Pending::Variables(shown, asks),
                    );
                }
                self.list();
            }
            DebugAsk::Fold { id } => {
                self.variables.fold(&id);
                self.list();
            }
        }
    }

    fn list(&mut self) {
        let (variables, total) = self.variables.listed();
        let state = self.change();
        (state.variables, state.variables_total) = (variables, total);
    }

    /// Starts `goal`, once the adapter that runs has let go of its own program.
    fn begin(&mut self, goal: Goal) {
        if !self.idle() {
            self.next = Some(goal);
            return self.stop();
        }
        self.run = self.run.wrapping_add(1);
        self.cancel = Arc::default();
        self.variables = Variables::default();
        self.held.clear();
        self.maps = Maps::default();
        self.launched.clear();
        let launch = match &goal {
            Goal::Launch(launch, _) => Some(launch.clone()),
            Goal::Attach(_) => None,
        };
        let program = match &goal {
            Goal::Launch(launch, _) => launch
                .program
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            Goal::Attach(pid) => format!("process {pid}"),
        };
        let state = self.change();
        *state = DebugState {
            began: state.began,
            rev: state.rev,
            root: mem::take(&mut state.root),
            status: DebugStatus::Building,
            program,
            launch,
            watches: mem::take(&mut state.watches),
            ..DebugState::default()
        };
        for watch in &mut state.watches {
            *watch = DebugWatch {
                n: watch.n,
                expression: std::mem::take(&mut watch.expression),
                ..DebugWatch::default()
            };
        }
        self.goal = Some(goal.clone());
        self.look_at_marks();
        let (run, inputs, cancel) = (self.run, self.inputs.clone(), Arc::clone(&self.cancel));
        let (place, tools) = (self.place.clone(), self.tools);
        // A build takes as long as it takes, so it never holds the thread people's asks come to.
        std::thread::spawn(move || {
            let said = inputs.clone();
            let site = Site {
                home: &place.home,
                root: &place.root,
                tools,
                stopped: Arc::new(move || cancel.load(Ordering::SeqCst)),
                say: &|role, text| {
                    let _debugger_gone = said.send(Input::Said { run, role, text });
                },
                asked: yi_session::now_ms(),
            };
            let plan = match &goal {
                Goal::Launch(launch, _) => launch::plan(&site, launch),
                Goal::Attach(pid) => launch::attach(&site, *pid),
            };
            let plan = plan.map(Box::new);
            let _debugger_gone = inputs.send(Input::Planned { run, plan });
        });
    }

    pub(super) fn planned(&mut self, run: u32, plan: Result<Box<Plan>, Refused>) {
        if run != self.run || self.state.status != DebugStatus::Building {
            return;
        }
        let plan = match plan {
            Ok(plan) => *plan,
            Err(refused) => {
                let status = match refused.missing {
                    true => DebugStatus::Missing,
                    false => DebugStatus::Failed,
                };
                self.wrong(&refused.why);
                let state = self.change();
                (state.status, state.reason) = (status, clip(&refused.why));
                return;
            }
        };
        self.root = self.numbered();
        self.focus = self.root;
        let ids = (self.run, self.root);
        let started = Process::start(&plan.adapter, &self.place.home, ids, &self.inputs);
        let (process, link) = match started {
            Ok(started) => started,
            Err(why) => {
                return self.fail(&format!(
                    "{} could not be started: {why}",
                    plan.adapter.name
                ));
            }
        };
        self.process = Some(process);
        let state = self.change();
        state.status = DebugStatus::Starting;
        plan.adapter.name.clone_into(&mut state.adapter);
        let start = (plan.request.to_owned(), plan.arguments.clone());
        self.plan = Some(plan);
        if let Some(link) = link {
            self.greet(self.root, link, start);
        }
    }

    /// The server takes connections: the run's own session opens.
    pub(super) fn listening(&mut self, run: u32) {
        let Some(plan) = self.plan.as_ref().filter(|_| run == self.run) else {
            return;
        };
        let start = (plan.request.to_owned(), plan.arguments.clone());
        if let Err(why) = self.join(self.root, start) {
            self.fail(&why);
        }
    }

    fn join(&mut self, conn: u32, start: (String, Value)) -> Result<(), String> {
        let process = self.process.as_ref().ok_or("no debugger runs")?;
        let link = process.connect(conn, &self.inputs);
        let link =
            link.map_err(|error| format!("the debugger did not take a connection: {error}"))?;
        self.greet(conn, link, start);
        Ok(())
    }

    fn numbered(&mut self) -> u32 {
        self.next_conn = self.next_conn.wrapping_add(1);
        self.next_conn
    }

    fn greet(&mut self, conn: u32, link: Conn, start: (String, Value)) {
        let id = self.plan.as_ref().map(|plan| plan.adapter.id);
        let args = json!({
            "clientID": "yi", "clientName": "Yi", "adapterID": id.unwrap_or_default(),
            "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
            "supportsVariableType": true, "supportsVariablePaging": true,
            "supportsStartDebuggingRequest": true,
        });
        let session = Session {
            link,
            start,
            can: dap::Capabilities::default(),
            configured: false,
            paused: None,
            threads: Vec::new(),
            program: None,
        };
        self.sessions.insert(conn, session);
        self.send(conn, "initialize", args, Pending::Initialize);
    }

    /// Ends the adapter, if one runs, and what is left of its program unless a person attached to
    /// it; says `status` and `reason` of a run that was live, and starts what waited for its end.
    fn end(&mut self, status: DebugStatus, reason: &str) {
        self.cancel.store(true, Ordering::SeqCst);
        let sessions = mem::take(&mut self.sessions);
        self.process = None;
        if !self.attached() {
            let programs = sessions.values().filter_map(|s| s.program.as_ref());
            (programs.filter_map(Named::end)).for_each(|left| self.wrong(&left));
        }
        self.plan = None;
        self.pending.clear();
        self.stopping = None;
        self.stopped_at = None;
        self.frame_ids.clear();
        self.shown = self.shown.wrapping_add(1);
        if self.state.status.live() {
            self.over_with(status, reason);
        }
        // The one line a [`super::Debug::command`] stops at goes with its run.
        self.look_at_marks();
        if let Some(goal) = self.next.take() {
            self.begin(goal);
        }
    }

    fn attached(&self) -> bool {
        matches!(self.goal, Some(Goal::Attach(_)))
    }

    fn over_with(&mut self, status: DebugStatus, reason: &str) {
        let state = self.change();
        state.status = status;
        reason.clone_into(&mut state.reason);
        state.pid = None;
        state.threads.clear();
        state.thread = None;
        state.frames.clear();
        state.frames_total = None;
        state.frame = 0;
        state.variables.clear();
        state.variables_total = None;
    }

    fn fail(&mut self, why: &str) {
        self.wrong(why);
        self.end(DebugStatus::Failed, &clip(why));
    }

    pub(super) fn send(&mut self, conn: u32, command: &'static str, args: Value, what: Pending) {
        self.seq = self.seq.saturating_add(1);
        let bytes = frame(&request(self.seq, command, args));
        let Some(session) = self.sessions.get(&conn) else {
            return;
        };
        if let Err(TrySendError::Full(_)) = session.link.writer.try_send(bytes) {
            return self.fail("the debugger stopped reading what it is sent");
        }
        let waiting = Waiting {
            what,
            command,
            conn,
            since: Instant::now(),
            late: false,
        };
        self.pending.insert(self.seq, waiting);
    }

    fn answer(&mut self, conn: u32, to: (u64, &str), answer: Result<Value, String>) {
        self.seq = self.seq.saturating_add(1);
        let bytes = frame(&response(self.seq, to.0, to.1, answer));
        if let Some(session) = self.sessions.get(&conn) {
            let _an_adapter_that_reads_nothing_is_given_up_at_the_next_request =
                session.link.writer.try_send(bytes);
        }
    }

    fn pause(&mut self) {
        if self.state.status != DebugStatus::Running {
            return self.wrong("the program is not running");
        }
        self.send(self.focus, "threads", json!({}), Pending::Pausing);
    }

    /// Asks the adapter to end its program, or to let go of one a person attached to. Before a
    /// launch is configured there is none, and an adapter that hangs there is not waited for.
    fn stop(&mut self) {
        if self.idle() {
            return self.wrong("no program is being debugged");
        }
        let attached = self.attached();
        if !self.sessions.values().any(|s| attached || s.configured) {
            return self.end(DebugStatus::Stopped, "");
        }
        if self.stopping.is_none() {
            let args = json!({"terminateDebuggee": !attached});
            self.stopping = Instant::now().checked_add(GRACE);
            self.send(self.root, "disconnect", args, Pending::Disconnect);
        }
    }

    /// Ends an adapter a person stopped once its time is up, and says once that an answer is late.
    pub(super) fn tick(&mut self) {
        let now = Instant::now();
        if self.marks.stamp() != self.marks_seen {
            self.look_at_marks();
        } else if self.texts.look(&self.place.home) {
            self.show_lines();
        }
        if self.stopping.is_some_and(|at| now >= at) {
            return self.over();
        }
        let late = self.pending.iter_mut().find(|(_, waiting)| {
            let limit = match waiting.what {
                Pending::Initialize | Pending::Start => self.tools.start,
                _ => self.tools.answer,
            };
            !waiting.late && now.duration_since(waiting.since) >= limit
        });
        let Some((_, waiting)) = late else { return };
        waiting.late = true;
        let took = now.duration_since(waiting.since).as_secs();
        let why = format!(
            "the debugger has not answered {} in {took} s",
            waiting.command
        );
        match waiting.what {
            Pending::Initialize => self.fail(&why),
            _ => self.wrong(&format!("{why}; it is still waited for, and Stop ends it")),
        }
    }

    /// The run's end, however the adapter left: an exit it said stays what is shown.
    fn over(&mut self) {
        match self.state.status {
            DebugStatus::Exited => self.end(DebugStatus::Exited, ""),
            _ => self.end(DebugStatus::Stopped, ""),
        }
    }

    /// An adapter's output ended, or broke a bound: the run is over, or one of its processes is.
    pub(super) fn ended(&mut self, conn: u32, why: &str) {
        if conn != self.root || self.process.is_none() {
            return self.left(conn);
        }
        if self.stopping.is_some() || self.state.status == DebugStatus::Exited {
            return self.over();
        }
        self.fail(why);
    }

    fn left(&mut self, conn: u32) {
        if conn == self.root || self.sessions.remove(&conn).is_none() {
            return;
        }
        self.pending.retain(|_, waiting| waiting.conn != conn);
        if conn == self.focus {
            let next = self.sessions.keys().copied().next_back();
            self.focus = next.unwrap_or(self.root);
            self.runs_on(self.focus);
        }
        self.threads();
    }

    pub(super) fn said(&mut self, run: u32, role: DebugRole, text: &str) {
        if run == self.run {
            self.say(role, text);
        }
    }

    pub(super) fn message(&mut self, conn: u32, message: Message) {
        if !self.sessions.contains_key(&conn) {
            return;
        }
        match message {
            Message::Response {
                request_seq,
                success,
                message,
                body,
            } => {
                if let Some(waiting) = self.pending.remove(&request_seq) {
                    let refused = message.unwrap_or_else(|| "refused".to_owned());
                    let reply = success.then_some(body).ok_or(refused);
                    self.answered(conn, waiting.what, reply);
                }
            }
            Message::Event { event, body } => self.event(conn, &event, &body),
            Message::Request {
                seq,
                command,
                arguments,
            } => {
                let answer = self.asked(&command, &arguments);
                self.answer(conn, (seq, &command), answer);
            }
            Message::Other => {}
        }
    }

    /// What an adapter asks of its client.
    fn asked(&mut self, command: &str, arguments: &Value) -> Result<Value, String> {
        match command {
            "startDebugging" => {
                let ask: dap::StartDebugging = body(arguments);
                if !matches!(ask.request.as_str(), "launch" | "attach") {
                    return Err(format!("no such start: {}", ask.request));
                }
                let conn = self.numbered();
                self.join(conn, (ask.request, ask.configuration))?;
                let shown = self.sessions.get(&self.focus);
                if self.focus == self.root || shown.is_none_or(|s| s.paused.is_none()) {
                    self.focus = conn;
                }
                Ok(json!({}))
            }
            _ => Err("not supported by this client".to_owned()),
        }
    }

    fn answered(&mut self, conn: u32, what: Pending, reply: Result<Value, String>) {
        if what == Pending::Eval {
            // What a person waits for is not held behind what the program prints.
            self.rests = PACE;
        }
        match (what, reply) {
            (Pending::Initialize, Err(why)) => {
                self.fail(&format!("the debugger did not start: {why}"))
            }
            (Pending::Initialize, Ok(reply)) => self.start(conn, &reply),
            (Pending::Start, Err(why)) if conn == self.root => self.fail(&why),
            (Pending::Watch(n), reply) => self.watched(n, reply),
            (Pending::Variables(shown, asks), reply) if shown == self.shown => {
                self.arrived(asks, reply);
            }
            (Pending::Scopes(shown), reply) if shown == self.shown => {
                self.scopes(&reply.unwrap_or_default());
            }
            (
                Pending::Start
                | Pending::Eval
                | Pending::Pause
                | Pending::Pausing
                | Pending::Breakpoints(_),
                Err(why),
            ) => {
                self.wrong(&why);
            }
            (Pending::Resume(stood), Err(why)) => {
                self.wrong(&why);
                if self.live() {
                    self.paused(conn, &stood);
                }
            }
            (Pending::Stack(thread), Err(why)) => self.no_stack(conn, thread, &why),
            (_, Err(_)) => {}
            (Pending::Breakpoints(sent), Ok(reply)) => self.verified(conn, &sent, &reply),
            (Pending::Threads(want), Ok(reply)) => self.threads_of(conn, want, &reply),
            (Pending::Pausing, Ok(reply)) => {
                let got: dap::Threads = body(&reply);
                match got.threads.first() {
                    Some(thread) => {
                        self.send(
                            conn,
                            "pause",
                            json!({"threadId": thread.id}),
                            Pending::Pause,
                        );
                    }
                    None => self.wrong("the program has no thread to pause yet"),
                }
            }
            (Pending::Stack(thread), Ok(reply)) => self.stack(conn, thread, &reply),
            (Pending::MoreFrames, Ok(reply)) => self.frames(&reply),
            (Pending::Eval, Ok(reply)) => {
                let got: dap::Evaluated = body(&reply);
                for line in got.result.lines() {
                    self.say(DebugRole::Output, line);
                }
                // What was typed may have set a variable.
                self.read_frame();
            }
            // A server stays up after its last program; every other adapter leaves on its own.
            (Pending::Disconnect, Ok(_)) => {
                let server = self.plan.as_ref().map(|plan| plan.adapter.speaks);
                if server == Some(Speaks::Socket) {
                    self.over();
                }
            }
            (
                Pending::Start
                | Pending::Configured
                | Pending::Resume(_)
                | Pending::Pause
                | Pending::Scopes(_)
                | Pending::Variables(..),
                Ok(_),
            ) => {}
        }
    }

    fn start(&mut self, conn: u32, reply: &Value) {
        let Some(session) = self.sessions.get_mut(&conn) else {
            return;
        };
        session.can = body(reply);
        let (request, args) = session.start.clone();
        let command = match request.as_str() {
            "attach" => "attach",
            _ => "launch",
        };
        self.send(conn, command, args, Pending::Start);
    }

    fn event(&mut self, conn: u32, event: &str, reply: &Value) {
        match event {
            "initialized" => self.configure(conn),
            "stopped" => {
                let stopped: dap::Stopped = body(reply);
                self.paused(conn, &stopped);
            }
            "continued" => {
                if let Some(session) = self.sessions.get_mut(&conn) {
                    session.paused = None;
                }
                self.runs_on(conn);
            }
            "process" => {
                let process: dap::Process = body(reply);
                let pid = process.system_process_id;
                let program = pid.and_then(|pid| self.process.as_ref()?.named(pid));
                if let Some(session) = self.sessions.get_mut(&conn) {
                    session.program = program;
                }
                let state = self.change();
                state.pid = pid;
                if state.status == DebugStatus::Starting {
                    state.status = DebugStatus::Running;
                }
            }
            "breakpoint" => {
                self.bound(conn, &body::<dap::BreakpointEvent>(reply).breakpoint);
            }
            "output" => {
                let output: dap::Output = body(reply);
                let role = match output.category.as_deref() {
                    Some("telemetry") => return,
                    Some("stderr") => DebugRole::Error,
                    _ => DebugRole::Output,
                };
                self.output(&role, &output.output);
            }
            "exited" => {
                let exited: dap::Exited = body(reply);
                let code = exited.exit_code.map(|code| format!("exit code {code}"));
                self.exited(&code.unwrap_or_default());
            }
            "terminated" if conn == self.root => {
                if self.state.status != DebugStatus::Exited {
                    self.exited("");
                }
                self.stop();
            }
            "terminated" => self.left(conn),
            _ => {}
        }
    }

    /// The program is over: nothing it paused at is shown any more, and its output stays.
    fn exited(&mut self, reason: &str) {
        self.shown = self.shown.wrapping_add(1);
        self.frame_ids.clear();
        self.variables.forget();
        self.pending.retain(|_, waiting| !waiting.what.shows());
        let state = self.change();
        *state = DebugState {
            status: DebugStatus::Exited,
            reason: reason.to_owned(),
            threads: Vec::new(),
            thread: None,
            frames: Vec::new(),
            frames_total: None,
            frame: 0,
            variables: Vec::new(),
            variables_total: None,
            ..mem::take(state)
        };
    }

    /// The files a launch names: the one typed, and the one its runtime is given.
    fn runs(&self) -> Vec<String> {
        let Some(Goal::Launch(launch, _)) = &self.goal else {
            return Vec::new();
        };
        let typed = (self.place.root)
            .join(launch.cwd.as_deref().unwrap_or_default())
            .join(&launch.program);
        let typed: PathBuf = typed.components().collect();
        let given = self
            .plan
            .as_ref()
            .and_then(|plan| plan.arguments.get("program"));
        let given = given.and_then(Value::as_str).map(str::to_owned);
        std::iter::once(typed.to_string_lossy().into_owned())
            .chain(given)
            .collect()
    }

    /// The program starts: from here on its files are what they are now, whatever is saved.
    fn configure(&mut self, conn: u32) {
        // `js-debug` says it is ready twice in one session.
        match self.sessions.get_mut(&conn) {
            Some(session) if !session.configured => session.configured = true,
            _ => return,
        }
        let marked = self.held.iter().map(|mark| mark.kept.path.clone());
        for path in marked.chain(self.runs()).collect::<Vec<_>>() {
            self.launched(&path);
        }
        let paths: BTreeSet<String> = (self.held.iter())
            .filter(|mark| !mark.kept.off)
            .map(|mark| mark.kept.path.clone())
            .collect();
        for path in &paths {
            self.set_breakpoints(conn, path);
        }
        let runs = self.runs();
        for path in paths.into_iter().chain(runs).collect::<BTreeSet<_>>() {
            if conn == self.root && kept(&self.place.home, Path::new(&path)).is_some() {
                self.wrong(&format!(
                    "{path} has unsaved edits: the saved file is what runs"
                ));
            }
        }
        self.send(conn, "configurationDone", json!({}), Pending::Configured);
        if self.state.status == DebugStatus::Starting {
            self.change().status = DebugStatus::Running;
        }
    }
}

/// A session's folder and the project it is a checkout of.
pub(super) fn whole(place: Place) -> Place {
    let real = |path: PathBuf| path.canonicalize().unwrap_or(path);
    Place {
        home: place.home,
        root: real(place.root),
        project: real(place.project),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with output that comes as fast as it can told seconds late, or with an answer to what
    /// a person typed held behind it.
    #[test]
    fn output_waits_a_second_at_the_most_and_an_answer_does_not_wait_for_it() {
        let millis = |bytes| rest(bytes).as_millis();
        assert_eq!(
            [0, 5_000, 5_100, 99_900, 100_000, 100_100, 900_000].map(millis),
            [50, 50, 51, 999, 1000, 1000, 1000]
        );
        let nowhere = || PathBuf::from("/nonexistent/é");
        let place = Place {
            home: nowhere(),
            root: nowhere(),
            project: nowhere(),
        };
        let (inputs, _inbox) = std::sync::mpsc::sync_channel(1);
        let mut debugger = Debugger::new(place, launch::TOOLS, Arc::new(|_| {}), inputs);
        debugger.output(
            &DebugRole::Output,
            &format!("{}\n", "é".repeat(1000)).repeat(450),
        );
        debugger.publish();
        let told = debugger.told_at;
        debugger.output(&DebugRole::Output, "READY\n");
        let after = |wait| told.and_then(|at| at.checked_add(wait));
        assert_eq!(debugger.due(), after(REST));
        debugger.answered(0, Pending::Eval, Ok(json!({"result": "42"})));
        assert_eq!(debugger.due(), after(PACE));
    }
}
