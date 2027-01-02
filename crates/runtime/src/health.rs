//! Yi's own failures, read off the session files: which call failed, on which build, and how much
//! it cost. Counting is plain code and the files are the only record.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use yi_types::entry::Entry;
use yi_types::event::ToolErrorKind;
use yi_types::health::{BuildRecord, HealthState};
use yi_types::message::{AgentMessage, Attribution, StopReason};
use yi_types::telemetry::ErrorClass;
use yi_types::wire::Mutation;

use crate::rollup::DAY_MS;

/// One session counts for at most this many of a failure, so a single runaway hides nothing else.
pub const SESSION_CAP: u64 = 25;
const STATE: &str = ".yi/health.json";
const LOCK: &str = ".yi/health.flock";
/// Words in a reply that says no more than "go on" while to-dos are open.
const NUDGE_WORDS: usize = 3;

static BUILD: OnceLock<&'static str> = OnceLock::new();

/// The version this process stamps into the sessions it runs; unset, nothing is stamped.
pub fn set_build(version: &'static str) {
    let _first_wins = BUILD.set(version);
}

/// Invariant: written as a turn starts, never as a session opens: a session only looked at keeps
/// its modified time, which is what every scan skips files by.
pub(crate) fn stamp(store: &yi_session::SharedSession) {
    let Some(version) = BUILD.get() else { return };
    let mut session = yi_session::lock_session(store);
    let last = session.custom_records::<BuildRecord>(yi_session::EntryOrder::NewestFirst, Some(1));
    if last.first().is_some_and(|last| last.version == *version) {
        return;
    }
    let record = BuildRecord {
        version: (*version).to_owned(),
        extra: serde_json::Map::new(),
    };
    let _a_lost_stamp_reads_as_an_unknown_version = session.append_custom_record(&record);
}

/// Where a failure is fixed: in Yi, or in the person's logins, limits and network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Yi,
    Setup,
}

/// The kind a failed tool result is counted under; `None` when the call did not fail.
pub fn kind_of(is_error: bool, details: &Value) -> Option<&str> {
    if details.get("outcome").and_then(Value::as_str) == Some("held") {
        return Some("held");
    }
    is_error.then(|| ToolErrorKind::from_details(details).unwrap_or("uncategorised"))
}

enum Verdict<'a> {
    Fine,
    /// The command or the code ran and failed: the project's own.
    Project,
    Yi(&'a str),
}

fn judge<'a>(tool: &str, is_error: bool, details: &'a Value, text: &str) -> Verdict<'a> {
    let exit = details.get("exitCode").and_then(Value::as_i64);
    let Some(kind) = kind_of(is_error, details) else {
        return match exit {
            Some(code) if code != 0 => Verdict::Project,
            _ => Verdict::Fine,
        };
    };
    match kind {
        // The person stopped it.
        "aborted" => Verdict::Fine,
        "uncategorised" => match tool {
            "bash" if details.get("timedOut").and_then(Value::as_bool) == Some(true) => {
                Verdict::Yi("timed_out")
            }
            "bash" if exit.is_some_and(|code| code != 0) || text.contains("exit code: ") => {
                Verdict::Project
            }
            "ipython"
                if !text.contains("site-packages/rlm/") && !text.contains("site-packages/yi/") =>
            {
                Verdict::Project
            }
            _ => Verdict::Yi(kind),
        },
        _ => Verdict::Yi(kind),
    }
}

/// Words of an error line that name it. Past them a line lists what this one call was about, and
/// one refusal splits into a row per file, to-do or call id.
const NAMING_WORDS: usize = 6;

/// The naming words with quoted text, paths, hashes and numbers taken out.
fn normalized(line: &str) -> String {
    static RULES: LazyLock<Option<[(Regex, &str); 4]>> = LazyLock::new(|| {
        Some([
            (Regex::new(r#"'[^']*'|"[^"]*"|`[^`]*`"#).ok()?, "S"),
            (Regex::new(r"(?:/[\w.@+-]+)+").ok()?, "P"),
            (Regex::new(r"\b[0-9a-f]{8,}\b").ok()?, "H"),
            (Regex::new(r"\d+(?:[-, ]+\d+)*,?").ok()?, "N"),
        ])
    });
    let mut line = line.to_lowercase();
    for (rule, with) in RULES.iter().flatten() {
        line = rule.replace_all(&line, *with).into_owned();
    }
    let words: Vec<&str> = line.split_whitespace().take(NAMING_WORDS).collect();
    words.join(" ")
}

/// Incident: a refusal every tool can meet was one row a tool, so the audit's largest failure
/// ranked ninth; the tool is what the row shows, never what it is counted under.
fn fingerprint(kind: &str, line: &str) -> String {
    let digest = Sha256::digest(normalized(line));
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{kind}/{hex}")
}

struct Kind {
    id: String,
    whose: Whose,
    line: String,
}

struct Failed {
    kind: usize,
    tool: String,
    family: usize,
    at_ms: u64,
    version: Option<String>,
    model: Option<String>,
}

/// A root session and its subagents: one piece of work, and one session in every count.
#[derive(Default)]
struct Family {
    unattended: bool,
    versions: Vec<String>,
    calls: Vec<u64>,
    nudges: Vec<u64>,
    project: Vec<u64>,
}

#[derive(Default)]
pub struct Health {
    kinds: Vec<Kind>,
    failed: Vec<Failed>,
    families: Vec<Family>,
    pub files: u64,
    pub unreadable: u64,
    pub bad_lines: u64,
}

/// One failure's cost over a window.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    /// The tool it hit most, or the provider.
    pub tool: String,
    pub whose: Whose,
    /// The first line of the error, as last recorded.
    pub line: String,
    /// Calls lost, at most [`SESSION_CAP`] a session; the rank.
    pub lost: u64,
    pub total: u64,
    pub sessions: usize,
    /// The most any one session lost.
    pub worst: u64,
    pub first_ms: u64,
    pub last_ms: u64,
    /// Calls lost per version; a session from before builds were stamped is under `unknown`.
    pub versions: BTreeMap<String, u64>,
    pub models: BTreeMap<String, u64>,
}

pub const UNKNOWN_VERSION: &str = "unknown";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub sessions: usize,
    pub calls: usize,
    /// Commands and code that ran and failed: the project's, never Yi's.
    pub project: usize,
    pub nudges: usize,
    pub unstamped: usize,
}

/// `<cwd>/<file>.jsonl` and everything under `<cwd>/<file>/` are one family; a legacy `rlm-*`
/// directory is its own.
fn family_key(dir: &Path, path: &Path) -> PathBuf {
    let relative = path.strip_prefix(dir).unwrap_or(path);
    let mut key = PathBuf::new();
    for part in relative.components() {
        let name = part.as_os_str().to_string_lossy();
        if name == "children" || name.starts_with("sub-") {
            return key;
        }
        key.push(part);
    }
    key.with_extension("")
}

/// One file's lines folded into `health`.
struct Fold<'a> {
    health: &'a mut Health,
    index: &'a mut HashMap<String, usize>,
    seen: &'a mut HashSet<(String, u64)>,
    since_ms: u64,
    family: usize,
    version: Option<String>,
    /// The newest line of each sort, parsed only when a failure or a reply needs it.
    reply: Option<&'a str>,
    model: Option<Option<String>>,
    todos: Option<&'a str>,
}

impl<'a> Fold<'a> {
    fn line(&mut self, line: &'a str) {
        // The writer puts the marker in the first hundred bytes; a line can run to megabytes.
        const HEAD: usize = 256;
        let whole = line.as_bytes();
        let head = whole.get(..HEAD).unwrap_or(whole);
        let is = |mark: &str| head.windows(mark.len()).any(|at| at == mark.as_bytes());
        if is("\"role\":\"toolResult\"") {
            self.result(line);
        } else if is("\"role\":\"assistant\"") {
            self.reply = Some(line);
            self.model = None;
            if line.contains("\"stopReason\":\"error\"") {
                self.provider_error(line);
            }
        } else if is("\"role\":\"user\"") {
            self.nudge(line);
        } else if is("\"customType\":\"todo\"") {
            self.todos = Some(line);
        } else if is("\"customType\":\"yi_build\"") {
            if let Some(build) =
                custom(line).and_then(|data| serde_json::from_value::<BuildRecord>(data).ok())
            {
                self.version = Some(build.version.clone());
                self.with_family(|family| family.versions.push(build.version));
            }
        } else if is("\"customType\":\"ext_state2\"") && unattended(line) {
            self.with_family(|family| family.unattended = true);
        }
    }

    fn with_family(&mut self, change: impl FnOnce(&mut Family)) {
        self.health.families.get_mut(self.family).map(change);
    }

    fn message(&mut self, line: &str) -> Option<(AgentMessage, u64)> {
        match serde_json::from_str::<Mutation>(line) {
            Ok(Mutation::Entry {
                entry: Entry::Message {
                    message, timestamp, ..
                },
                ..
            }) => Some((message, timestamp)),
            Ok(_) => None,
            Err(_) => {
                self.health.bad_lines = self.health.bad_lines.saturating_add(1);
                None
            }
        }
    }

    fn result(&mut self, line: &str) {
        let Some((
            AgentMessage::ToolResult {
                tool_call_id,
                tool_name,
                content,
                details,
                is_error,
                ..
            },
            timestamp,
        )) = self.message(line)
        else {
            return;
        };
        // A fork copies its parent's entries, and one call is counted once.
        if timestamp < self.since_ms || !self.seen.insert((tool_call_id, timestamp)) {
            return;
        }
        self.with_family(|family| family.calls.push(timestamp));
        let details = details.unwrap_or(Value::Null);
        let text = match is_error {
            true => yi_types::message::join_text(&content, "\n"),
            false if kind_of(is_error, &details).is_none() => String::new(),
            false => yi_types::message::join_text(&content, "\n"),
        };
        match judge(&tool_name, is_error, &details, &text) {
            Verdict::Fine => {}
            Verdict::Project => self.with_family(|family| family.project.push(timestamp)),
            Verdict::Yi(kind) => {
                let said = (text.lines()).find(|line| line.contains(char::is_alphanumeric));
                let said = said.unwrap_or_default().trim();
                let id = fingerprint(kind, said);
                self.failure(id, tool_name, Whose::Yi, said, timestamp);
            }
        }
    }

    fn provider_error(&mut self, line: &str) {
        let Some((
            AgentMessage::Assistant {
                provider,
                error_message,
                ..
            },
            timestamp,
        )) = self.message(line)
        else {
            return;
        };
        if timestamp < self.since_ms || !self.seen.insert((provider.clone(), timestamp)) {
            return;
        }
        let class = ErrorClass::from_provider_text(&error_message.unwrap_or_default()).to_string();
        let id = format!("{provider}/{class}");
        self.failure(id, provider, Whose::Setup, &class, timestamp);
    }

    fn failure(&mut self, id: String, tool: String, whose: Whose, said: &str, at_ms: u64) {
        let next = self.health.kinds.len();
        let kind = *self.index.entry(id.clone()).or_insert(next);
        if kind == next {
            self.health.kinds.push(Kind {
                id,
                whose,
                line: String::new(),
            });
        }
        if let Some(kind) = self.health.kinds.get_mut(kind) {
            said.clone_into(&mut kind.line);
        }
        let model = self.model();
        self.health.failed.push(Failed {
            kind,
            tool,
            family: self.family,
            at_ms,
            version: self.version.clone(),
            model,
        });
    }

    fn model(&mut self) -> Option<String> {
        if self.model.is_none() {
            self.model = Some(match self.reply.and_then(|line| self.message(line)) {
                Some((
                    AgentMessage::Assistant {
                        provider, model, ..
                    },
                    _,
                )) => Some(format!("{provider}/{model}")),
                _ => None,
            });
        }
        self.model.clone().flatten()
    }

    /// Yi stopped with to-dos open and the person had to say so.
    fn nudge(&mut self, line: &str) {
        let (Some(reply), Some(todos)) = (self.reply, self.todos) else {
            return;
        };
        let Some((message, timestamp)) = self.message(line) else {
            return;
        };
        let AgentMessage::User {
            attribution: Attribution::Unproven | Attribution::User,
            ..
        } = &message
        else {
            return;
        };
        let words = message.plain_text().split_whitespace().count();
        if timestamp < self.since_ms || words == 0 || words > NUDGE_WORDS || !open_todos(todos) {
            return;
        }
        let ended = matches!(
            self.message(reply),
            Some((AgentMessage::Assistant { stop_reason, .. }, _))
                if !matches!(stop_reason, StopReason::ToolUse | StopReason::Pending)
        );
        if ended && self.seen.insert(("nudge".to_owned(), timestamp)) {
            self.with_family(|family| family.nudges.push(timestamp));
        }
    }
}

fn custom(line: &str) -> Option<Value> {
    match serde_json::from_str::<Mutation>(line).ok()? {
        Mutation::Entry {
            entry: Entry::Custom { data, .. },
            ..
        } => data,
        _ => None,
    }
}

/// The mode slot a headless session's prompt carries; a file from before builds were stamped has it.
fn unattended(line: &str) -> bool {
    custom(line)
        .and_then(|data| data.get("slots").and_then(Value::as_array).cloned())
        .is_some_and(|slots| {
            (slots.iter())
                .any(|slot| slot.get("name").and_then(Value::as_str) == Some("unattended"))
        })
}

fn open_todos(line: &str) -> bool {
    let Some(data) = custom(line) else {
        return false;
    };
    let phases = data.pointer("/list/phases").and_then(Value::as_array);
    phases.is_some_and(|phases| {
        phases
            .iter()
            .filter_map(|phase| phase.get("items").and_then(Value::as_array))
            .flatten()
            .filter_map(|item| item.get("state").and_then(Value::as_str))
            .any(|state| state == "pending" || state == "running")
    })
}

/// Every tool result and provider error dated `since_ms` or later under `dir`.
pub fn scan(dir: &Path, since_ms: u64) -> Health {
    let mut files = Vec::new();
    crate::rollup::jsonl_files(dir, since_ms, &mut files);
    files.sort();
    let mut health = Health::default();
    let (mut index, mut seen, mut families) = (HashMap::new(), HashSet::new(), HashMap::new());
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            health.unreadable = health.unreadable.saturating_add(1);
            continue;
        };
        health.files = health.files.saturating_add(1);
        let next = health.families.len();
        let family = *families.entry(family_key(dir, &path)).or_insert(next);
        if family == next {
            health.families.push(Family::default());
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut fold = Fold {
            health: &mut health,
            index: &mut index,
            seen: &mut seen,
            since_ms,
            family,
            version: None,
            reply: None,
            model: None,
            todos: None,
        };
        text.lines().for_each(|line| fold.line(line));
    }
    health
}

/// A row being counted, its calls by session and by tool.
type Tally<'a> = (Row, HashMap<usize, u64>, BTreeMap<&'a str, u64>);

impl Health {
    fn in_group(&self, family: usize, automated: bool) -> bool {
        self.families
            .get(family)
            .is_some_and(|family| family.unattended == automated)
    }

    pub fn totals(&self, automated: bool, since_ms: u64) -> Totals {
        let recent = |stamps: &[u64]| stamps.iter().filter(|at| **at >= since_ms).count();
        let mut totals = Totals::default();
        for family in &self.families {
            let calls = recent(&family.calls);
            if family.unattended != automated || calls == 0 {
                continue;
            }
            totals.sessions = totals.sessions.saturating_add(1);
            totals.calls = totals.calls.saturating_add(calls);
            totals.project = totals.project.saturating_add(recent(&family.project));
            totals.nudges = totals.nudges.saturating_add(recent(&family.nudges));
            let unstamped = usize::from(family.versions.is_empty());
            totals.unstamped = totals.unstamped.saturating_add(unstamped);
        }
        totals
    }

    /// The person's own sessions, or the automated ones, ranked by calls lost since `since_ms`.
    pub fn rank(&self, automated: bool, since_ms: u64) -> Vec<Row> {
        let mut rows: BTreeMap<usize, Tally<'_>> = BTreeMap::new();
        for failed in &self.failed {
            if failed.at_ms < since_ms || !self.in_group(failed.family, automated) {
                continue;
            }
            let Some(kind) = self.kinds.get(failed.kind) else {
                continue;
            };
            let (row, sessions, tools) = rows.entry(failed.kind).or_insert_with(|| {
                let row = Row {
                    id: kind.id.clone(),
                    tool: String::new(),
                    whose: kind.whose,
                    line: kind.line.clone(),
                    lost: 0,
                    total: 0,
                    sessions: 0,
                    worst: 0,
                    first_ms: failed.at_ms,
                    last_ms: failed.at_ms,
                    versions: BTreeMap::new(),
                    models: BTreeMap::new(),
                };
                (row, HashMap::new(), BTreeMap::new())
            });
            let bump = |count: &mut u64| *count = count.saturating_add(1);
            bump(&mut row.total);
            bump(sessions.entry(failed.family).or_default());
            bump(tools.entry(failed.tool.as_str()).or_default());
            row.first_ms = row.first_ms.min(failed.at_ms);
            row.last_ms = row.last_ms.max(failed.at_ms);
            // A subagent's file has no stamp of its own when its build is its root's.
            let version = failed.version.clone().or_else(|| {
                let family = self.families.get(failed.family)?;
                family.versions.last().cloned()
            });
            bump(
                row.versions
                    .entry(version.unwrap_or_else(|| UNKNOWN_VERSION.to_owned()))
                    .or_default(),
            );
            if let Some(model) = &failed.model {
                bump(row.models.entry(model.clone()).or_default());
            }
        }
        let mut rows: Vec<Row> = rows
            .into_values()
            .map(|(mut row, sessions, tools)| {
                let most = tools.iter().max_by_key(|(_, n)| **n);
                row.tool = most.map_or(String::new(), |(tool, _)| (*tool).to_owned());
                row.sessions = sessions.len();
                row.worst = sessions.values().copied().max().unwrap_or(0);
                row.lost = sessions
                    .values()
                    .fold(0, |sum, n| sum.saturating_add((*n).min(SESSION_CAP)));
                row
            })
            .collect();
        rows.sort_by(|a, b| b.lost.cmp(&a.lost).then_with(|| a.id.cmp(&b.id)));
        rows
    }

    /// The ids whose rate over the last days is at least three times the four weeks before: a trial
    /// the report lists and no notice reads, since a replay raised as many on shuffled dates.
    pub fn rising(&self, now_ms: u64) -> Vec<String> {
        const WINDOW: u64 = 7;
        const BASE: u64 = 28;
        const MIN_CALLS: u64 = 200;
        let day = |at: u64| now_ms.saturating_sub(at) / DAY_MS;
        let mut calls: BTreeMap<u64, u64> = BTreeMap::new();
        for family in self.families.iter().filter(|family| !family.unattended) {
            for at in &family.calls {
                let count = calls.entry(day(*at)).or_default();
                *count = count.saturating_add(1);
            }
        }
        let over = |from: u64, to: u64| calls.range(from..to).map(|(_, n)| *n).sum::<u64>();
        let Some(window) = (1..=WINDOW).find(|days| *days == WINDOW || over(0, *days) >= MIN_CALLS)
        else {
            return Vec::new();
        };
        let (recent, base) = (over(0, window), over(window, window.saturating_add(BASE)));
        if recent < MIN_CALLS || base < MIN_CALLS.saturating_mul(2) {
            return Vec::new();
        }
        let mut counts: BTreeMap<usize, (HashMap<usize, u64>, u64)> = BTreeMap::new();
        for failed in &self.failed {
            if !self.in_group(failed.family, false) {
                continue;
            }
            let (now, before) = counts.entry(failed.kind).or_default();
            if day(failed.at_ms) < window {
                let count = now.entry(failed.family).or_default();
                *count = count.saturating_add(1);
            } else if day(failed.at_ms) < window.saturating_add(BASE) {
                *before = before.saturating_add(1);
            }
        }
        let rose = |(now, before): &(HashMap<usize, u64>, u64)| {
            let seen = now.values().sum::<u64>() as f64;
            let expected = (before.saturating_add(1)) as f64 * recent as f64 / base as f64;
            let wide = now.len() >= 3 && seen >= expected + 3.0 * expected.sqrt();
            let flood = now.values().any(|count| *count >= SESSION_CAP);
            seen >= 5.0 && seen >= 3.0 * expected && (wide || flood)
        };
        (counts.iter())
            .filter(|(_, counts)| rose(counts))
            .filter_map(|(kind, _)| self.kinds.get(*kind).map(|kind| kind.id.clone()))
            .collect()
    }
}

/// `docs/known-fixes.json`: a failure's id and the version that fixed it.
pub type Fixes = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    Unknown,
    /// Fixed in this version, which the running build already holds.
    Held(String),
    /// Fixed in this version, newer than the running build.
    Newer(String),
    /// Seen again on this version, which holds the fix.
    CameBack(String),
}

pub(crate) fn dotted(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

pub fn fix_of(row: &Row, fixes: &Fixes, running: &str) -> Fix {
    let Some((fixed, at)) = fixes
        .get(&row.id)
        .and_then(|fixed| Some((fixed.clone(), dotted(fixed)?)))
    else {
        return Fix::Unknown;
    };
    let seen = (row.versions.keys())
        .filter_map(|version| dotted(version).map(|parts| (parts, version)))
        .filter(|(parts, _)| *parts >= at)
        .max();
    match seen {
        Some((_, version)) => Fix::CameBack(version.clone()),
        None if dotted(running).is_some_and(|running| running < at) => Fix::Newer(fixed),
        None => Fix::Held(fixed),
    }
}

/// `text` with every secret shape masked; withheld whole when the masker cannot build.
pub fn masked(text: &str) -> String {
    let Some(mut redactor) = yi_tools::Redactor::new() else {
        return "[not shown: the secret masker could not build]".to_owned();
    };
    let mut clean = Vec::new();
    redactor.push(text.as_bytes(), &mut clean);
    redactor.finish(&mut clean);
    String::from_utf8_lossy(&clean).into_owned()
}

fn read_state(home: &Path) -> HealthState {
    std::fs::read(home.join(STATE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_state(home: &Path, state: &HealthState) {
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _a_lost_state_only_repeats_a_notice =
            yi_session::replace_file(&home.join(STATE), &bytes);
    }
}

/// Once a day, one session's worst flood of a single failure becomes the line the next session
/// opens with. On a thread nothing joins: a process that ends first leaves the check to the next.
pub fn check_daily(
    home: &Path,
    sessions: &Path,
    version: &str,
) -> Option<std::thread::JoinHandle<()>> {
    let now = yi_session::now_ms();
    if now.saturating_sub(read_state(home).checked_ms) < DAY_MS {
        return None;
    }
    let lock = yi_session::try_lock_file(&home.join(LOCK)).ok()?.ok()?;
    let (home, sessions, version) = (
        home.to_path_buf(),
        sessions.to_path_buf(),
        version.to_owned(),
    );
    let check = std::thread::Builder::new().spawn(move || {
        let mut state = read_state(&home);
        // Read again under the lock: a check that just ended elsewhere already counted this day.
        if now.saturating_sub(state.checked_ms) >= DAY_MS {
            // Days with no session leave a gap the next check covers; the first check reads one day.
            let since = match state.checked_ms {
                0 => now.saturating_sub(DAY_MS),
                last => last.max(now.saturating_sub(30 * DAY_MS)),
            };
            let flood = scan(&sessions, since)
                .rank(false, since)
                .into_iter()
                .filter(|row| row.whose == Whose::Yi && row.worst >= SESSION_CAP)
                .filter(|row| state.told.get(&row.id) != Some(&version))
                .max_by_key(|row| row.worst);
            if let Some(row) = flood {
                state.pending = Some(notice(&row));
                state.told.insert(row.id, version);
            }
            state.checked_ms = now;
            write_state(&home, &state);
        }
        drop(lock);
    });
    check.ok()
}

fn notice(row: &Row) -> String {
    let did = match row.id.split('/').next() {
        Some("denied" | "held" | "invalid_args") => "was refused",
        Some("not_run") => "was skipped",
        _ => "failed",
    };
    format!(
        "Yi health: `{}` {did} {} times in one session for the same reason. See it with `yi stats --by failures`, or ask me about it.",
        row.tool, row.worst
    )
}

/// The line the last check left, taken so one session shows it once.
pub fn take_notice(home: &Path) -> Option<String> {
    read_state(home).pending.as_ref()?;
    let lock = yi_session::try_lock_file(&home.join(LOCK)).ok()?.ok()?;
    let mut state = read_state(home);
    let line = state.pending.take();
    write_state(home, &state);
    drop(lock);
    line
}
