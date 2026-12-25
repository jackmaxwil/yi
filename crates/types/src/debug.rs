//! One debugger per session, run by the host: the `_yi/debug` verb, its notice, the stored
//! breakpoints, and [`DebugView`], the one client side every app folds the notices through.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
}

/// The debugger as every app shows it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugState {
    /// When this debugger began, in milliseconds since 1970: a client that sees a later one
    /// starts over, since its session was loaded again.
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
    pub line: u64,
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

/// One breakpoint, on the wire by whole path and on disk under the project's folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakpoint {
    pub path: String,
    pub line: u64,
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
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where the breakpoints of `project` are kept, named by the folder Yi was started in.
#[must_use]
pub fn breakpoints_file(home: &Path, project: &Path) -> PathBuf {
    let name = crate::draft::hash(project.as_os_str().as_encoded_bytes());
    home.join(".yi/breakpoints").join(format!("{name}.json"))
}

/// Where `line`, counted from 1, went when `was` became `now`: a line the change did not touch
/// moves with its text, and one inside it stays as near as the new text allows.
#[must_use]
pub fn follow(was: &str, now: &str, line: u64) -> u64 {
    let (old, new): (Vec<&str>, Vec<&str>) = (was.split('\n').collect(), now.split('\n').collect());
    let at = usize::try_from(line.saturating_sub(1)).unwrap_or(usize::MAX);
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()).saturating_sub(head);
    let ends = old.iter().rev().zip(new.iter().rev()).take(room);
    let tail = ends.take_while(|(a, b)| a == b).count();
    let to = if at < head {
        at
    } else if at >= old.len().saturating_sub(tail) {
        at.saturating_add(new.len()).saturating_sub(old.len())
    } else {
        at.min(new.len().saturating_sub(tail).saturating_sub(1).max(head))
    };
    u64::try_from(to).unwrap_or(line).saturating_add(1)
}

/// The debugger as one client holds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugView {
    pub state: DebugState,
    lines: BTreeMap<u64, DebugLine>,
}

impl DebugView {
    /// Takes an answer or a notice, whichever order they came in.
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

/// The `[…]` row for a list cut at [`PAGE`]: what shows, what there is, and what brings more.
#[must_use]
pub fn more(shown: usize, total: Option<u64>, noun: &str, next: &str) -> Option<String> {
    let total = total.filter(|total| u64::try_from(shown).is_ok_and(|shown| shown < *total))?;
    Some(format!(
        "[… {shown} of {total} {noun} ({PAGE} at a time); {next}]"
    ))
}
