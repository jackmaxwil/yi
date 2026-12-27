//! One debugger per session, run by the host: the `_yi/debug` verb, its notice, the stored
//! breakpoints, and [`DebugView`], the one client side every app folds the notices through.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEBUG_METHOD: &str = "_yi/debug";
/// The session update sent when the debugger, its breakpoints or its output moved.
pub const DEBUG_CHANGED: &str = "_yi/debug_changed";

/// Output lines the host and a client keep; past it the oldest go.
pub const MAX_LINES: usize = 500;
/// Frames, and variables of one parent, that one ask brings.
pub const PAGE: usize = 100;

/// `_yi/debug` params: the session whose debugger is asked, and what is asked of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugParams {
    pub session_id: String,
    #[serde(flatten)]
    pub ask: DebugAsk,
}

/// What a person asks of the debugger. A path may be under the session's folder or whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum DebugAsk {
    /// Everything as it stands, output lines included; no other ask is answered with them.
    Look,
    Launch(DebugLaunch),
    Attach {
        pid: u32,
    },
    Continue,
    Pause,
    Over,
    Into,
    Out,
    Restart,
    Stop,
    /// Shows another thread of the paused program, by [`DebugThread::id`].
    Thread {
        id: String,
    },
    /// Shows the variables of frame `n`, counted from the top.
    Frame {
        n: usize,
    },
    /// The next [`PAGE`] frames.
    Frames,
    /// Sets the breakpoint on a line, or changes the one there.
    Break(Breakpoint),
    Unbreak {
        path: String,
        line: u64,
    },
    /// Watches an expression; `n` changes the watch of that number instead.
    Watch {
        expression: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<u64>,
    },
    Unwatch {
        n: u64,
    },
    Eval {
        text: String,
    },
    /// Opens a variable by [`DebugVariable::id`], or brings its next [`PAGE`] children; an empty
    /// id brings the next of the frame's own.
    Expand {
        id: String,
    },
    Fold {
        id: String,
    },
}

/// A program to run under the debugger, chosen by its file: a source file, a built program, or an
/// interpreter whose arguments name one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugLaunch {
    pub program: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The folder it runs in; the session's when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl DebugLaunch {
    /// The launch a typed line asks for: `cd DIR && NAME=value program args`, quoted as a shell's.
    pub fn typed(line: &str) -> Result<Self, String> {
        let mut words = words(line)?.into_iter().peekable();
        let mut launch = Self::default();
        if words.peek().is_some_and(|word| word == "cd") {
            words.next();
            launch.cwd = words.next();
            if words.next().as_deref() != Some("&&") {
                return Err("after a folder comes && and the program".to_owned());
            }
        }
        while let Some((name, value)) = words.peek().and_then(|word| assignment(word)) {
            launch.env.insert(name, value);
            words.next();
        }
        launch.program = words.next().ok_or("name a program or a file to debug")?;
        launch.args = words.collect();
        Ok(launch)
    }

    /// The line [`Self::typed`] reads back as this launch.
    #[must_use]
    pub fn line(&self) -> String {
        let cwd = self.cwd.iter().map(|cwd| format!("cd {} &&", quoted(cwd)));
        let env = (self.env.iter()).map(|(name, value)| format!("{name}={}", quoted(value)));
        let rest = std::iter::once(&self.program).chain(&self.args);
        let words: Vec<String> = cwd
            .chain(env)
            .chain(rest.map(|word| quoted(word)))
            .collect();
        words.join(" ")
    }
}

fn assignment(word: &str) -> Option<(String, String)> {
    let (name, value) = word.split_once('=')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    named.then(|| (name.to_owned(), value.to_owned()))
}

/// `word` as a shell reads it back, in quotes only when it needs them.
#[must_use]
pub fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:=,@%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word) = (Vec::new(), None::<String>);
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => word.get_or_insert_default().extend(chars.next()),
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote is not closed".to_owned());
    }
    words.extend(word);
    Ok(words)
}

/// `_yi/debug`'s answer and `_yi/debug_changed`: the state when it moved, and the output lines
/// written since the last notice.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpDebugChanged {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Box<DebugState>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<DebugLine>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where the program stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugStatus {
    #[default]
    Idle,
    /// The debugger this program needs is not installed; `reason` holds the install command.
    Missing,
    Building,
    Starting,
    Running,
    Paused,
    Exited,
    Stopped,
    Failed,
    #[serde(untagged)]
    Other(String),
}

impl DebugStatus {
    #[must_use]
    pub fn word(&self) -> &str {
        match self {
            Self::Idle => "idle",
            Self::Missing => "not installed",
            Self::Building => "building",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Exited => "exited",
            Self::Stopped => "stopped",
            Self::Failed => "error",
            Self::Other(word) => word,
        }
    }

    /// A program is being built, started, run or held.
    #[must_use]
    pub fn live(&self) -> bool {
        matches!(
            self,
            Self::Building | Self::Starting | Self::Running | Self::Paused
        )
    }

    /// Whether `ask` can move a program that stands so; any other ask can always be made.
    #[must_use]
    pub fn takes(&self, ask: &DebugAsk) -> bool {
        match ask {
            DebugAsk::Continue | DebugAsk::Over | DebugAsk::Into | DebugAsk::Out => {
                *self == Self::Paused
            }
            DebugAsk::Pause => *self == Self::Running,
            DebugAsk::Restart => !matches!(self, Self::Idle | Self::Building),
            DebugAsk::Stop => self.live(),
            _ => true,
        }
    }
}

/// The debugger as every app shows it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugState {
    /// Counts the debuggers this host began, so a client told of a later one starts over.
    pub began: u64,
    /// Counts up with each change, so a client keeps the newer of two that crossed.
    pub rev: u64,
    /// The session's folder, links resolved: a path here that is under it is that file of the
    /// session's, however an app came to its folder.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    pub status: DebugStatus,
    /// The debugger's name, as `LLDB`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub adapter: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// What runs, so any app can start it again or change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<DebugLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u64>,
    /// Why it paused, ended or could not start.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<DebugThread>,
    /// The thread whose frames these are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<DebugFrame>,
    /// Frames the thread has in all, when more than `frames`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_total: Option<u64>,
    /// The frame whose variables these are, counted from the top.
    #[serde(default)]
    pub frame: usize,
    /// A child follows its parent, however deep.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<DebugVariable>,
    /// The frame's own variables in all, when more than those shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variables_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watches: Vec<DebugWatch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breakpoints: Vec<Breakpoint>,
    /// The debugger is still answering for this stop, so the lists above may be the last one's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl DebugState {
    /// How many frames show where other lists share their room, until the rest are asked for: a
    /// harness puts twenty under a test. The frame shown is always one of them.
    #[must_use]
    pub fn few_frames(&self) -> usize {
        let few = FEW_FRAMES.max(self.frame.saturating_add(1));
        few.min(self.frames.len())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugThread {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugFrame {
    pub name: String,
    /// The whole path; absent for a frame with no source on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 0 when `unbound` says why there is none.
    pub line: u64,
    /// Why no line of the file as it is now is known to be this frame's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unbound: Option<String>,
}

impl DebugFrame {
    /// The file and the line to show it at, when both are known.
    pub fn place(&self) -> Option<(&str, u64)> {
        let path = self.path.as_deref()?;
        self.unbound.is_none().then_some((path, self.line))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugVariable {
    /// Its names from the frame down, joined by a dot; the same at the next stop.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub name: String,
    pub value: String,
    #[serde(default, rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// The value at the last stop, when it was another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expandable: bool,
    /// Its children in all, when more than those shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugWatch {
    pub n: u64,
    pub expression: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

/// One breakpoint: on the wire by whole path, on the line its text is on now; on disk by its path
/// under the project's folder, on the line it had in `text`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakpoint {
    pub path: String,
    pub line: u64,
    /// On disk alone: which of [`StoredBreakpoints::texts`] its line counts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Stops only where this holds, in the program's own language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// Prints this and runs on; `{expression}` inside it is evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// Stops here in this run.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hits: u64,
    /// Why this run cannot stop here, as the debugger says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unbound: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn is_zero(count: &u64) -> bool {
    *count == 0
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugLine {
    /// Counts every line this debugger wrote, from 1.
    pub n: u64,
    pub role: DebugRole,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugRole {
    /// What a person typed for the debugger to evaluate.
    Input,
    #[default]
    Output,
    Error,
    #[serde(untagged)]
    Other(String),
}

/// One project's breakpoints on disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredBreakpoints {
    pub project: String,
    pub breakpoints: Vec<Breakpoint>,
    /// Each text a breakpoint was set in, by its hash.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where the breakpoints of `project` are kept, named by the folder Yi was started in.
#[must_use]
pub fn breakpoints_file(home: &Path, project: &Path) -> PathBuf {
    let name = crate::draft::hash(project.as_os_str().as_encoded_bytes());
    home.join(".yi/breakpoints").join(format!("{name}.json"))
}

/// The debugger as one client holds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugView {
    pub state: DebugState,
    lines: BTreeMap<u64, DebugLine>,
}

impl DebugView {
    /// Takes the answer to an ask, which is how the host's one debugger stands: another one than
    /// this shows took its place, and its count may have begun again with the host.
    pub fn answered(&mut self, changed: AcpDebugChanged) {
        let began = changed.state.as_ref().map(|state| state.began);
        if began.is_some_and(|began| began != self.state.began) {
            *self = Self::default();
        }
        self.take(changed);
    }

    /// Takes a notice, or an answer it crossed.
    pub fn take(&mut self, changed: AcpDebugChanged) {
        if let Some(state) = changed.state {
            if state.began < self.state.began {
                return;
            }
            if state.began > self.state.began {
                self.lines.clear();
            } else if state.rev < self.state.rev {
                return self.wrote(changed.lines);
            }
            self.state = *state;
        }
        self.wrote(changed.lines);
    }

    fn wrote(&mut self, lines: Vec<DebugLine>) {
        self.lines
            .extend(lines.into_iter().map(|line| (line.n, line)));
        while self.lines.len() > MAX_LINES {
            self.lines.pop_first();
        }
    }

    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &DebugLine> + ExactSizeIterator {
        self.lines.values()
    }

    /// The row that stands above the oldest line kept when older ones are gone.
    #[must_use]
    pub fn cut(&self) -> Option<String> {
        let last = *self.lines.last_key_value()?.0;
        let kept = self.lines.len();
        (u64::try_from(kept).is_ok_and(|kept| kept < last)).then(|| {
            format!(
                "[… newest {kept} of {last} lines (MAX_LINES {MAX_LINES}); older ones are not kept]"
            )
        })
    }

    /// `path` as it is under the session's folder, or whole when it is not.
    #[must_use]
    pub fn relative<'a>(&self, path: &'a str) -> &'a str {
        let root = Some(self.state.root.as_str()).filter(|root| !root.is_empty());
        root.and_then(|root| path.strip_prefix(root)?.strip_prefix('/'))
            .unwrap_or(path)
    }

    /// The breakpoint on `line` of the file at the whole path `path`.
    #[must_use]
    pub fn breakpoint(&self, path: &str, line: u64) -> Option<&Breakpoint> {
        self.state
            .breakpoints
            .iter()
            .find(|mark| mark.path == path && mark.line == line)
    }
}

/// What an ask of a person came to whose answer the lost connection took along.
pub const UNSURE: &str =
    "The connection dropped before the answer came, so this may or may not have been done.";

/// Why no breakpoint is set on a file whose text a timeline stands over, or its clashes.
pub const UNDER_TIMELINE: &str = "Close the timeline to set a breakpoint";
pub const UNDER_CLASHES: &str = "Settle this file first, then set a breakpoint";

/// How long an app waits for the answer to a look before it asks again.
pub const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// One session's debugger as an app holds it: the host tells of every change once it answered a
/// look. The times are counted from any one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugHeld {
    pub view: DebugView,
    /// Why the last ask was refused, until one is answered.
    pub refused: Option<String>,
    /// The host has no debugger: [`Self::refused`] says to update it.
    pub older: bool,
    /// [`Self::refused`] is about what a person asked, so a look that is answered leaves it.
    theirs: bool,
    look: Look,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Look {
    #[default]
    Never,
    /// Asked at this time, with no answer yet.
    Asked(Duration),
    Answered,
}

impl DebugHeld {
    /// Whether a look goes out now: none did, or the last has had no answer for [`LOOK_AGAIN`].
    pub fn look(&mut self, now: Duration) -> bool {
        let due = match self.look {
            Look::Never => true,
            Look::Asked(at) => !self.older && now.saturating_sub(at) >= LOOK_AGAIN,
            Look::Answered => false,
        };
        if due && self.asked() {
            let why = || "Yi did not answer; asking again".to_owned();
            self.refused.get_or_insert_with(why);
        }
        if due {
            self.look = Look::Asked(now);
        }
        due
    }

    /// Whether a look went out since the host last changed.
    #[must_use]
    pub fn asked(&self) -> bool {
        self.look != Look::Never
    }

    /// The host may stand otherwise by now: its worker was replaced, or the link came back.
    pub fn forget(&mut self) {
        (self.look, self.older) = (Look::Never, false);
    }

    /// Takes why an ask came to nothing; `look` when it was a look.
    pub fn refuse(&mut self, look: bool, why: String) {
        if self.older || !(look && self.theirs) {
            (self.refused, self.theirs) = (Some(why), !look);
        }
    }

    /// Takes an answer, however late; `look` when it was a look's.
    pub fn answered(&mut self, look: bool, changed: AcpDebugChanged) {
        if look {
            self.look = Look::Answered;
        }
        if !(look && self.theirs) {
            (self.refused, self.theirs) = (None, false);
        }
        self.older = false;
        self.view.answered(changed);
    }
}

/// What a line typed in a debugger's pane is for.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugField {
    /// What to run, or `attach PID`.
    Start,
    Eval,
    /// A new watch, or the one with this number.
    Watch(Option<u64>),
    Condition(Breakpoint),
    Print(Breakpoint),
}

impl DebugField {
    /// This field with its breakpoint as `view` has it now; none once that breakpoint is gone.
    #[must_use]
    pub fn now(self, view: &DebugView) -> Option<Self> {
        let held = |mark: Breakpoint| view.breakpoint(&mark.path, mark.line).cloned();
        Some(match self {
            Self::Condition(mark) => Self::Condition(held(mark)?),
            Self::Print(mark) => Self::Print(held(mark)?),
            other => other,
        })
    }

    /// What `typed` asks for here: nothing typed takes away what the line changes.
    pub fn ask(self, typed: &str) -> Result<Option<DebugAsk>, String> {
        let text = typed.trim();
        let some = (!text.is_empty()).then(|| text.to_owned());
        Ok(match self {
            Self::Start => Some(started(text)?),
            Self::Eval => some.map(|text| DebugAsk::Eval { text }),
            Self::Watch(n) => match (n, some) {
                (Some(n), None) => Some(DebugAsk::Unwatch { n }),
                (n, some) => some.map(|expression| DebugAsk::Watch { expression, n }),
            },
            Self::Condition(mark) => Some(DebugAsk::Break(Breakpoint {
                condition: some,
                ..mark
            })),
            Self::Print(mark) => Some(DebugAsk::Break(Breakpoint { log: some, ..mark })),
        })
    }
}

/// The ask a press on a line's gutter makes: the breakpoint there goes, or one is set.
#[must_use]
pub fn toggled(held: Option<&Breakpoint>, path: &str, line: u64) -> DebugAsk {
    let path = path.to_owned();
    match held {
        Some(_) => DebugAsk::Unbreak { path, line },
        None => DebugAsk::Break(Breakpoint {
            path,
            line,
            ..Breakpoint::default()
        }),
    }
}

/// The ask a typed start line makes: `attach PID`, or what [`DebugLaunch::typed`] reads.
pub fn started(line: &str) -> Result<DebugAsk, String> {
    let launch = DebugLaunch::typed(line)?;
    match (launch.program.as_str(), launch.args.as_slice()) {
        ("attach", [pid]) => {
            let pid = pid.parse();
            let pid = pid.map_err(|_| "attach takes the number of a running program")?;
            Ok(DebugAsk::Attach { pid })
        }
        _ => Ok(DebugAsk::Launch(launch)),
    }
}

pub const FEW_FRAMES: usize = 5;

/// The `[…]` row for a list cut at [`PAGE`]: what shows, what there is, and what brings more.
#[must_use]
pub fn more(shown: usize, total: Option<u64>, noun: &str, next: &str) -> Option<String> {
    let total = total.filter(|total| u64::try_from(shown).is_ok_and(|shown| shown < *total))?;
    Some(format!(
        "[… {shown} of {total} {noun} ({PAGE} at a time); {next}]"
    ))
}
