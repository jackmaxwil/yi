//! Cache outcomes as a fold over the session JSONL (design C5): a request that reads more than
//! 1,024 tokens less than the prompt before it gets one named cause, and two unexplained total
//! misses on a route whose engine prices writes or whose usage reports them raise one notice, as
//! does a route that read back less than it wrote over its last ten requests. No LLM, nothing stored.
//! A cause names only what usage shows: which marks were sent is not in the record.
//! The same fold estimates the next gap and write for the cost-minimising TTL choice (D315):
//! [`CacheAdvice::cheapest`] writes a loop request's history for an hour when the hour's write
//! premium on the tokens the request writes costs less than the expected rewrite a five-minute
//! entry would pay, the chance of that rewrite being the session's own share of pauses between
//! five minutes and an hour.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use yi_ai::breakpoints::{Engine, Ttl};
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, ToolErrorKind, Wait};
use yi_types::message::{AgentMessage, Content, StopReason};
use yi_types::model::CACHE_DIAGNOSTIC;
use yi_types::model::Model;

use crate::AgentSession;
use crate::hosts::{Fault, HostBook};

pub const CACHE_ALERT_TYPE: &str = "cache_alert";

const SLACK: u64 = 1024;
/// Requests a route's reads are weighed against its writes over, for the reuse alarm.
const REUSE_WINDOW: usize = 10;
/// Below the largest minimum cacheable prompt (Claude Haiku 4.5), a total miss is expected.
const MIN_CACHEABLE: u64 = 4096;
const FIVE_MINUTES_MS: u64 = 5 * 60 * 1000;
const HOUR_MS: u64 = 60 * 60 * 1000;
/// Pseudo-gaps added to the short band: one pause early in a short session counts for a third
/// of its gaps rather than a half.
const SHORT_PSEUDO_GAPS: f64 = 2.0;
const DRILL_HOLD_MS: u64 = HOUR_MS;
/// Consecutive unexplained requests that wrote the prompt and read nothing back, on one route.
const ZERO_READ_WRITES: u32 = 4;
/// Why a request read less than the prompt before it, in the order the causes are tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissCause {
    ModelSwitch,
    /// Schema, tools or system moved: a yi bug since the system prompt is constant (D310).
    StableKeyChanged,
    Expired,
    UpstreamSwitch,
    /// The previous request wrote and this one did not read it back: an eviction, a mark on a
    /// tail no later request sends, or a route the fold cannot see.
    WriteNotRead,
    /// A write-billed route that neither wrote nor read: no mark sent, or every mark ignored.
    NothingCached,
    Unexplained,
}

impl MissCause {
    pub fn label(self) -> &'static str {
        match self {
            Self::ModelSwitch => "model switch",
            Self::StableKeyChanged => "stable key changed",
            Self::Expired => "gap exceeded TTL",
            Self::UpstreamSwitch => "upstream switch",
            Self::WriteNotRead => "previous write not read",
            Self::NothingCached => "nothing written or read",
            Self::Unexplained => "unexplained",
        }
    }

    /// The causes the total-miss tripwire counts. A named miss (a gap, a key change, a TTL or
    /// an upstream switch) is never evidence the route wastes its writes.
    pub fn is_unexplained(self) -> bool {
        matches!(
            self,
            Self::WriteNotRead | Self::NothingCached | Self::Unexplained
        )
    }
}

/// The tool calls of the last reply from a named host, until each has its result.
struct Calls {
    route: String,
    upstream: String,
    open: Vec<String>,
    valid: bool,
}

struct Request {
    route: String,
    prompt: u64,
    write: u64,
    stable: Option<String>,
    upstream: Option<String>,
    /// When the request started: a TTL runs from there (#873).
    at: u64,
    /// Its history breakpoints' TTL, as its `cache` diagnostic records.
    ttl: Ttl,
}

/// The string `key` of the first `kind` diagnostic a reply carries, if it carries one.
pub(crate) fn diagnostic_detail(
    diagnostics: Option<&[yi_types::message::AssistantMessageDiagnostic]>,
    kind: &str,
    key: &str,
) -> Option<String> {
    let note = diagnostics?.iter().find(|d| d.diagnostic_type == kind)?;
    Some(note.details.as_ref()?.get(key)?.as_str()?.to_owned())
}

#[derive(Default)]
pub struct MissTracker {
    last: Option<Request>,
    /// Gaps between request starts: within five minutes, within the hour, longer.
    gaps: [u32; 3],
    last_start: Option<u64>,
    /// Tokens a request adds to the prompt, smoothed (0.7 old, 0.3 new).
    growth: Option<u64>,
    /// Before D310 a late attach rewrote the system and the record carried no key.
    system_moved: bool,
    total_misses: u32,
    announced: bool,
    /// The current route's last [`REUSE_WINDOW`] requests, as (read, written) tokens.
    reuse: std::collections::VecDeque<(u64, u64)>,
    reuse_announced: bool,
    notice: Option<String>,
    reading: Option<String>,
    hosts: HostBook,
    calls: Option<Calls>,
    zero_read_writes: u32,
    /// When the tail mark is written again, and the route it was suspended on.
    tail_suspended: Option<(u64, String)>,
}

fn tokens(count: i64) -> u64 {
    u64::try_from(count).unwrap_or(0)
}

impl MissTracker {
    pub fn observe_entry(&mut self, entry: &Entry) -> Option<MissCause> {
        match entry {
            Entry::Message {
                message, timestamp, ..
            } => self.observe(message, *timestamp),
            // A declared reset: the history is rewritten, so the next request owes no read.
            Entry::Compaction { .. } | Entry::BranchSummary { .. } => {
                self.reset();
                None
            }
            Entry::Custom { custom_type, .. }
                if custom_type == yi_types::reclaim::RECLAIM_ENTRY_TYPE =>
            {
                self.reset();
                None
            }
            Entry::Custom { custom_type, .. } if crate::ext::is_state_entry(custom_type) => {
                self.system_moved = self.last.is_some();
                None
            }
            _ => None,
        }
    }

    pub fn observe(&mut self, message: &AgentMessage, at: u64) -> Option<MissCause> {
        if let AgentMessage::ToolResult {
            tool_call_id,
            details,
            ..
        } = message
        {
            self.judge_tool_result(tool_call_id, details.as_ref(), at);
            return None;
        }
        let AgentMessage::Assistant {
            api,
            provider,
            model,
            usage,
            diagnostics,
            ..
        } = message
        else {
            return None;
        };
        self.judge_host(message, at);
        let (read, write) = (tokens(usage.cache_read), tokens(usage.cache_write));
        let prompt = tokens(usage.input)
            .saturating_add(read)
            .saturating_add(write);
        if prompt == 0 || usage.unknown {
            return None;
        }
        let detail = |kind: &str, key: &str| diagnostic_detail(diagnostics.as_deref(), kind, key);
        let elapsed = diagnostics
            .iter()
            .flatten()
            .find(|d| d.diagnostic_type == CACHE_DIAGNOSTIC)
            .and_then(|note| note.details.as_ref()?.get("elapsed_ms")?.as_u64())
            .unwrap_or(0);
        let engine = Engine::of_route(api, provider, model);
        // A record from before D315 names no TTL: its history went out for five minutes.
        let request = Request {
            route: detail(CACHE_DIAGNOSTIC, "route")
                .unwrap_or_else(|| format!("{provider}/{model}")),
            prompt,
            write,
            stable: detail(CACHE_DIAGNOSTIC, "stable"),
            upstream: detail("upstream", "provider"),
            at: at.saturating_sub(elapsed),
            ttl: if detail(CACHE_DIAGNOSTIC, "ttl").as_deref() == Some(Ttl::Hour1.label()) {
                Ttl::Hour1
            } else {
                Ttl::Min5
            },
        };
        if let Some(start) = self.last_start {
            let gap = request.at.saturating_sub(start);
            let band = usize::from(gap > FIVE_MINUTES_MS) + usize::from(gap > HOUR_MS);
            if let Some(count) = self.gaps.get_mut(band) {
                *count = count.saturating_add(1);
            }
        }
        self.last_start = Some(request.at);
        if let Some(added) = self
            .last
            .as_ref()
            .and_then(|last| prompt.checked_sub(last.prompt))
        {
            self.growth = Some(self.growth.map_or(added, |growth| {
                growth
                    .saturating_mul(7)
                    .saturating_add(added.saturating_mul(3))
                    / 10
            }));
        }
        let moved = std::mem::take(&mut self.system_moved);
        let billed = !matches!(engine, Engine::Prefix) || request.write > 0;
        if self
            .last
            .as_ref()
            .is_some_and(|last| last.route != request.route)
        {
            self.reuse.clear();
            self.clear_drills();
        }
        let cause = self
            .last
            .as_ref()
            .filter(|last| last.prompt.saturating_sub(read) > SLACK)
            .map(|last| {
                let differs =
                    |a: &Option<String>, b: &Option<String>| a.is_some() && b.is_some() && a != b;
                if last.route != request.route {
                    MissCause::ModelSwitch
                } else if differs(&last.stable, &request.stable)
                    || (request.stable.is_none() && moved)
                {
                    MissCause::StableKeyChanged
                } else if request.at.saturating_sub(last.at) > lifetime_ms(last.ttl) {
                    MissCause::Expired
                } else if differs(&last.upstream, &request.upstream) {
                    MissCause::UpstreamSwitch
                } else if last.write > 0 {
                    MissCause::WriteNotRead
                } else if read == 0 && billed {
                    MissCause::NothingCached
                } else {
                    MissCause::Unexplained
                }
            });
        let unexplained = cause.is_some_and(MissCause::is_unexplained);
        self.total_misses = if unexplained && read == 0 && billed && prompt >= MIN_CACHEABLE {
            self.total_misses.saturating_add(1)
        } else {
            0
        };
        if self.total_misses >= 2 && !self.announced {
            self.announced = true;
            self.notice = cause.map(|cause| {
                let by = request
                    .upstream
                    .as_deref()
                    .map(|host| format!(" by {host}"))
                    .unwrap_or_default();
                format!(
                    "[cache] {} has read 0 cached tokens over {} requests ({}k prompt, cause: {}); every request is billed in full{by}. Check the catalog entry or report it.",
                    request.route,
                    self.total_misses,
                    prompt / 1000,
                    cause.label(),
                )
            });
        }
        // A miss a gap, a key change or a switch explains is not the route wasting its writes.
        if billed && cause.is_none_or(MissCause::is_unexplained) {
            if self.reuse.len() == REUSE_WINDOW {
                self.reuse.pop_front();
            }
            self.reuse.push_back((read, write));
        }
        self.escalate(&request, cause, read);
        self.reuse_alarm(&request.route);
        self.last = Some(request);
        cause
    }

    /// A reply from a named host: an overload or a gateway fault strikes it, a reply that
    /// arrived whole clears it and prices it.
    fn judge_host(&mut self, message: &AgentMessage, at: u64) {
        let AgentMessage::Assistant {
            provider,
            model,
            diagnostics,
            stop_reason,
            error_message,
            usage,
            content,
            ..
        } = message
        else {
            return;
        };
        let detail = |kind: &str, key: &str| diagnostic_detail(diagnostics.as_deref(), kind, key);
        let Some(upstream) = detail("upstream", "provider") else {
            self.calls = None;
            return;
        };
        let route =
            detail(CACHE_DIAGNOSTIC, "route").unwrap_or_else(|| format!("{provider}/{model}"));
        let open: Vec<String> = (content.iter())
            .filter_map(|block| match block {
                Content::ToolCall { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        self.calls = (!open.is_empty()).then(|| Calls {
            route: route.clone(),
            upstream: upstream.clone(),
            open,
            valid: false,
        });
        if *stop_reason != StopReason::Error {
            self.hosts.clean(Fault::Failing, &route, &upstream);
            let read = tokens(usage.cache_read);
            let prompt = (tokens(usage.input).saturating_add(read))
                .saturating_add(tokens(usage.cache_write));
            if prompt > 0
                && !usage.unknown
                && let Some(cost) = usage.cost.total.as_f64()
                && let Some(notice) = self
                    .hosts
                    .served(&route, &upstream, (prompt, read), cost, at)
            {
                self.notice.get_or_insert(notice);
            }
        } else if error_message.as_deref().is_some_and(host_failure)
            && let Some(notice) = self.hosts.strike(Fault::Failing, &route, &upstream, at)
        {
            self.notice = Some(notice);
        }
    }

    /// A result for the last reply's calls: once all are answered, a reply none of whose calls
    /// passed validation strikes its host, and one whose calls did clears it.
    fn judge_tool_result(&mut self, id: &str, details: Option<&serde_json::Value>, at: u64) {
        let Some(calls) = self.calls.as_mut() else {
            return;
        };
        if !calls.open.iter().any(|open| open == id) {
            return;
        }
        calls.open.retain(|open| open != id);
        let kind = details.and_then(|details| details.get("errorKind")?.as_str());
        calls.valid |= kind != Some(ToolErrorKind::InvalidArgs.as_str());
        if !calls.open.is_empty() {
            return;
        }
        let Some(calls) = self.calls.take() else {
            return;
        };
        if calls.valid {
            self.hosts
                .clean(Fault::BadToolCalls, &calls.route, &calls.upstream);
        } else if let Some(notice) =
            self.hosts
                .strike(Fault::BadToolCalls, &calls.route, &calls.upstream, at)
        {
            self.notice = Some(notice);
        }
    }

    /// Invariant: a gap explains its own miss, so only a host or a run moves the routing: a switch
    /// pins the host that read, two zero-read writes skip their host, four rest the tail.
    fn escalate(&mut self, request: &Request, cause: Option<MissCause>, read: u64) {
        let at = request.at;
        if read > 0
            && let Some(upstream) = request.upstream.clone()
        {
            self.reading = Some(upstream);
        }
        if cause == Some(MissCause::UpstreamSwitch)
            && let Some(upstream) = self.reading.as_deref()
            && let Some(notice) = self.hosts.prefer(
                &request.route,
                upstream,
                at,
                DRILL_HOLD_MS,
                "lost its cached prompt when OpenRouter moved it to another host",
            )
        {
            self.notice.get_or_insert(notice);
        }
        if let Some(upstream) = request.upstream.as_deref() {
            if read > 0 {
                self.hosts.clean(Fault::CacheCold, &request.route, upstream);
            } else if zero_read_write(request, cause, read)
                && let Some(notice) =
                    self.hosts
                        .strike(Fault::CacheCold, &request.route, upstream, at)
            {
                self.notice = Some(notice);
                (self.announced, self.reuse_announced) = (true, true);
            }
        }
        if read > 0
            && self
                .tail_suspended
                .as_ref()
                .is_some_and(|(_, route)| route == &request.route)
        {
            self.tail_suspended = None;
        }
        let suspended = self
            .tail_suspended
            .as_ref()
            .is_some_and(|(until, route)| route == &request.route && at < *until);
        let zero_read = !suspended && zero_read_write(request, cause, read);
        self.zero_read_writes = if zero_read {
            self.zero_read_writes.saturating_add(1)
        } else {
            0
        };
        if self.zero_read_writes >= ZERO_READ_WRITES {
            self.zero_read_writes = 0;
            self.tail_suspended = Some((at.saturating_add(DRILL_HOLD_MS), request.route.clone()));
        }
    }

    /// Invariant: a write is billed above plain input, so a route that read back less than it
    /// wrote over a full window paid that premium for nothing; one notice per session.
    fn reuse_alarm(&mut self, route: &str) {
        if self.reuse_announced || self.notice.is_some() || self.reuse.len() < REUSE_WINDOW {
            return;
        }
        let (read, written) = self
            .reuse
            .iter()
            .fold((0u64, 0u64), |(r, w), (read, write)| {
                (r.saturating_add(*read), w.saturating_add(*write))
            });
        if written < MIN_CACHEABLE || read >= written {
            return;
        }
        self.reuse_announced = true;
        self.notice = Some(format!(
            "[cache] {route} read back {}k of the {}k tokens it wrote to the cache over its last {REUSE_WINDOW} requests; each write is billed above plain input, so most of that premium bought nothing. Check the catalog entry or report it.",
            read / 1000,
            written / 1000,
        ));
    }

    /// The history was rewritten: the next request owes no read, and the reuse window restarts.
    fn reset(&mut self) {
        self.last = None;
        self.reuse.clear();
        self.clear_drills();
    }

    /// The drills were earned on one route's prompt: a new route or a rewrite restarts them.
    fn clear_drills(&mut self) {
        self.reading = None;
        self.hosts.drop_prefer();
        (self.zero_read_writes, self.tail_suspended) = (0, None);
    }

    /// What the fold advises; `None` before a first request and after a compaction.
    pub fn advice(&self) -> Option<CacheAdvice> {
        let last = self.last.as_ref();
        if last.is_none() && self.hosts.is_empty() {
            return None;
        }
        Some(CacheAdvice {
            last_start: last.map_or(0, |last| last.at),
            last_ttl: last.map_or(Ttl::Min5, |last| last.ttl),
            last_prompt: last.map_or(0, |last| last.prompt),
            growth: self.growth,
            gaps: self.gaps,
            hosts: self.hosts.clone(),
            tail_suspended: self.tail_suspended.clone(),
        })
    }

    /// The tripwire's text, once per session.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

/// The fold's advice for the next request: the TTL, the upstream to prefer, the tail mark.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheAdvice {
    pub last_start: u64,
    pub last_ttl: Ttl,
    pub last_prompt: u64,
    pub growth: Option<u64>,
    pub gaps: [u32; 3],
    pub hosts: HostBook,
    pub tail_suspended: Option<(u64, String)>,
}

/// Whether an error reply is the host's fault: a 429 or a 5xx, by HTTP status or by the code an
/// in-band error carries, or a stream the host ended with `error`; never the request's own 4xx.
fn host_failure(text: &str) -> bool {
    let code = |rest: &str| rest.get(..3).and_then(|code| code.parse::<u16>().ok());
    let status = (text.strip_prefix("HTTP ").and_then(code))
        .or_else(|| text.split(", code ").nth(1).and_then(code));
    match status {
        Some(code) => code == 429 || (500..600).contains(&code),
        None => text == "Provider finish_reason: error",
    }
}

/// An unexplained request that wrote the prompt and read none of it back.
fn zero_read_write(request: &Request, cause: Option<MissCause>, read: u64) -> bool {
    read == 0 && request.write > 0 && cause.is_some_and(MissCause::is_unexplained)
}

fn lifetime_ms(ttl: Ttl) -> u64 {
    match ttl {
        Ttl::Min5 => FIVE_MINUTES_MS,
        Ttl::Hour1 => HOUR_MS,
    }
}

fn tokens_f64(count: u64) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

impl CacheAdvice {
    /// The upstream `route`'s request at `now` asks for first, once a switch pinned one.
    pub fn pin(&self, now: u64, route: &str) -> Option<&str> {
        self.hosts.preferred(now, route)
    }

    /// The upstreams `route`'s request at `now` asks the router to skip.
    pub fn avoid(&self, now: u64, route: &str) -> Vec<&str> {
        self.hosts.skipped(now, route)
    }

    /// Whether `route`'s request at `now` writes a moving tail mark.
    pub fn tail(&self, now: u64, route: &str) -> bool {
        self.tail_suspended
            .as_ref()
            .is_none_or(|(until, suspended)| suspended != route || now >= *until)
    }

    /// The TTL whose expected cost over this request and the next is lower, at `model`'s own
    /// prices, for a request sent at `now` ms. An hour costs `(w1 − w5)` on the tokens this
    /// request writes: its growth while the last entry lives, the whole prompt once it is gone.
    /// It saves `(w5 − r)` on the prompt the next request would read, when the gap between them
    /// falls between five minutes and an hour; within five minutes either entry is read, past
    /// the hour neither is. A one-hour mark reads a live five-minute entry at its own position
    /// (probe F8), so switching costs no more than this. `w1` is twice the input price, as
    /// Anthropic prices it; the catalog has no field for it. A growth never seen is priced as
    /// the whole prompt. The chance of a middle gap is the session's own share of them, with
    /// [`SHORT_PSEUDO_GAPS`] added to the short band, so a session that has not yet paused that
    /// long keeps five minutes.
    pub fn cheapest(&self, model: &Model, now: u64) -> Ttl {
        let [short, middle, long] = self.gaps;
        if !matches!(Engine::of(model), Engine::Breakpoint { hour: true, .. }) {
            return Ttl::Min5;
        }
        let price = |number: &serde_json::Number| number.as_f64().unwrap_or(0.0);
        let (input, write, read) = (
            price(&model.cost.input),
            price(&model.cost.cache_write),
            price(&model.cost.cache_read),
        );
        if input <= 0.0 || write <= 0.0 {
            return Ttl::Min5;
        }
        let growth = self.growth.unwrap_or(self.last_prompt);
        let prompt = tokens_f64(self.last_prompt.saturating_add(self.growth.unwrap_or(0)));
        let written = if now.saturating_sub(self.last_start) <= lifetime_ms(self.last_ttl) {
            tokens_f64(growth)
        } else {
            prompt
        };
        let seen = f64::from(short) + f64::from(middle) + f64::from(long);
        let middle = f64::from(middle) / (seen + SHORT_PSEUDO_GAPS);
        if written * (2.0 * input - write) < middle * prompt * (write - read) {
            Ttl::Hour1
        } else {
            Ttl::Min5
        }
    }
}

/// Sibling ledgers read for their skips: the newest this many, written within the hour.
const SEED_FILES: usize = 20;
/// Bytes read from the end of each: a skip is earned on a session's latest requests.
const SEED_TAIL: u64 = 256 * 1024;

/// The skips this project's other sessions earned within the hour, folded from the tails of
/// their ledgers: a skip convicts a host, not a conversation, so it holds for every session.
pub fn seed_hosts(own: &Path, now: u64) -> HostBook {
    let mut book = HostBook::default();
    let cutoff =
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(now.saturating_sub(HOUR_MS)));
    let Some((dir, cutoff)) = own.parent().zip(cutoff) else {
        return book;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let modified = entry.metadata().ok()?.modified().ok()?;
            (path.extension().is_some_and(|ext| ext == "jsonl")
                && path != own
                && modified >= cutoff)
                .then_some((modified, path))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.truncate(SEED_FILES);
    for (_, path) in files {
        let mut tracker = MissTracker::default();
        for line in ledger_tail(&path).lines() {
            if let Ok(entry) = serde_json::from_str::<Entry>(line) {
                tracker.observe_entry(&entry);
            }
        }
        book.adopt(&tracker.hosts, now);
    }
    book
}

/// The last [`SEED_TAIL`] bytes of `path` from its first whole line; empty when unreadable.
fn ledger_tail(path: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(SEED_TAIL);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if start > 0 {
            let first = bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |at| at.saturating_add(1));
            bytes.drain(..first);
        }
        Ok(bytes)
    };
    read().map_or_else(
        |_| String::new(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// Watches the session's own requests, shows the notice when the tripwire fires, and hands
/// the fold's estimate to the session's provider for its next loop request.
pub fn attach(session: &AgentSession) {
    let tracker = Arc::new(Mutex::new(MissTracker::default()));
    let provider = Arc::clone(session.provider_arc());
    let (resumed, seeded) = (Arc::clone(&tracker), Arc::clone(&provider));
    session.on_attach(move |_, entries, _, file| {
        let mut folded = MissTracker::default();
        for entry in entries {
            folded.observe_entry(entry);
        }
        if let Some(file) = file {
            let now = yi_session::now_ms();
            folded.hosts.adopt(&seed_hosts(file, now), now);
        }
        // The process that wrote the ledger showed its notice; this one alerts on its own misses.
        (folded.notice, folded.announced, folded.total_misses) = (None, false, 0);
        (folded.reuse_announced, folded.reuse) = (false, Default::default());
        seeded.set_cache_advice(folded.advice());
        *resumed.lock().unwrap_or_else(PoisonError::into_inner) = folded;
    });
    session.show_notices(CACHE_ALERT_TYPE, move |event| {
        let mut tracker = tracker.lock().unwrap_or_else(PoisonError::into_inner);
        match event {
            AgentEvent::MessageEnd { message } => {
                tracker.observe(message, yi_session::now_ms());
            }
            AgentEvent::Wait {
                wait: Some(Wait::Compaction { .. }),
            } => tracker.reset(),
            _ => return tracker.take_notice(),
        }
        provider.set_cache_advice(tracker.advice());
        tracker.take_notice()
    });
}
