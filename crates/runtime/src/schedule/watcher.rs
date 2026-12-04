use std::path::Path;

use serde_json::Value;
use yi_tools::cut_row;
use yi_types::plan::doc::{TodoLabel, TodoState};
use yi_types::schedule::{Job, JobStatus, WatcherJob, WatcherSpec, WatcherTrigger};
use yi_types::todo::WATCH_PROGRESS_KEY;

use super::clock::{self, Fired};
use super::{HeartbeatService, JobStore, local_time};
use crate::todo::TodoStore;

pub const WATCHER_ACTOR: &str = "watcher";
pub const DEFAULT_INTERVAL_MS: u64 = 60_000;
pub const MIN_INTERVAL_MS: u64 = 1_000;
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// Incident: a watch on a log file that did not exist probed 20 times, each printing the same
/// `No such file or directory`, and woke nobody; this many identical failures in a row end it.
pub const REPEAT_FAILURES_LIMIT: u64 = 5;
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024;
pub const MAX_PROGRESS_CHARS: usize = 160;

const TRANSIENT_PATTERNS: [&str; 13] = [
    "connection timed out",
    "connection refused",
    "connection reset",
    "broken pipe",
    "could not resolve hostname",
    "temporary failure in name resolution",
    "no route to host",
    "network is unreachable",
    "operation timed out",
    "kex_exchange_identification",
    "ssh: connect to host",
    "host is down",
    "client_loop: send disconnect",
];

pub fn parse_duration_ms(raw: &str) -> Result<u64, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("duration cannot be empty".to_owned());
    }
    if let Ok(ms) = text.parse::<u64>() {
        return Ok(ms);
    }
    if let Some(ms_text) = text.strip_suffix("ms") {
        return ms_text
            .trim()
            .parse::<u64>()
            .map_err(|_| format!("invalid duration {raw:?}"));
    }
    let invalid = || format!("invalid duration {raw:?}; use e.g. 60s, 1.5m, 2h");
    let (amount, unit) = super::cron::split_amount_unit(text).ok_or_else(invalid)?;
    let unit_secs = super::cron::interval_unit_secs(unit)
        .ok_or_else(|| format!("unknown duration unit in {raw:?}; use s, m, h, or ms"))?;
    super::cron::scaled_ms(amount, unit_secs).ok_or_else(|| format!("duration {raw:?} overflows"))
}

pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let secs = ms / 1_000;
    let hours = secs / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem = secs % 60;
    match (hours, mins, rem) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

pub fn validate_spec(spec: &WatcherSpec) -> Result<(), String> {
    if spec.probe.trim().is_empty() {
        return Err("watch.probe cannot be empty".to_owned());
    }
    if let Some(every) = spec.every_ms
        && every < MIN_INTERVAL_MS
    {
        return Err(format!("watch.every must be at least {MIN_INTERVAL_MS}ms"));
    }
    if let Some(timeout) = spec.timeout_ms
        && timeout == 0
    {
        return Err("watch.timeout must be greater than 0".to_owned());
    }
    if let Some(stall) = spec.stall_ms
        && stall == 0
    {
        return Err("watch.stall must be greater than 0".to_owned());
    }
    for (field, expr) in [("success", &spec.success), ("fail", &spec.fail)] {
        if let Some(pattern) = expr.as_deref().and_then(|s| s.strip_prefix("regex:")) {
            regex::Regex::new(pattern)
                .map_err(|error| format!("watch.{field} has invalid regex {pattern:?}: {error}"))?;
        }
        if let Some(json_expr) = expr.as_deref().and_then(|s| s.strip_prefix("json:"))
            && !json_expr.contains('=')
        {
            return Err(format!(
                "watch.{field} json expression {json_expr:?} must have key=value"
            ));
        }
    }
    Ok(())
}

pub fn is_transient_error(exit_code: Option<i32>, timed_out: bool, output: &str) -> Option<String> {
    if timed_out {
        return Some("probe timed out".to_owned());
    }
    if exit_code == Some(255) {
        return Some("SSH/remote transport error (exit 255)".to_owned());
    }
    if exit_code == Some(0) {
        return None;
    }
    let lower = output.to_ascii_lowercase();
    for pattern in TRANSIENT_PATTERNS {
        if lower.contains(pattern) {
            return Some(format!("transient probe error: {pattern}"));
        }
    }
    None
}

fn json_match(stdout: &str, expr: &str) -> bool {
    let Some((key_path, wants)) = expr.split_once('=') else {
        return false;
    };
    let parsed: Option<Value> = serde_json::from_str(stdout.trim()).ok().or_else(|| {
        stdout
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .and_then(|line| serde_json::from_str(line.trim()).ok())
    });
    let Some(mut value) = parsed else {
        return false;
    };
    for segment in key_path.split('.').filter(|s| !s.is_empty()) {
        let Some(next) = value.get(segment) else {
            return false;
        };
        value = next.clone();
    }
    let got = match value.as_str() {
        Some(text) => text.to_owned(),
        None => serde_json::to_string(&value).unwrap_or_default(),
    };
    wants.split('|').any(|want| got == want)
}

pub fn matches_condition(
    expr: &str,
    cwd: &Path,
    exit_code: Option<i32>,
    stdout: &str,
    combined: &str,
) -> Result<bool, String> {
    let trimmed = expr.trim();
    if trimmed == "exit=0" {
        return Ok(exit_code == Some(0));
    }
    if trimmed == "exit!=0" {
        return Ok(exit_code.is_some_and(|code| code != 0));
    }
    if let Some(path) = trimmed.strip_prefix("file:") {
        return Ok(cwd.join(path.trim()).exists());
    }
    if let Some(pattern) = trimmed.strip_prefix("regex:") {
        return regex::Regex::new(pattern)
            .map(|re| re.is_match(combined))
            .map_err(|error| format!("invalid regex {pattern:?}: {error}"));
    }
    if let Some(spec) = trimmed.strip_prefix("json:") {
        return Ok(json_match(stdout, spec));
    }
    Ok(combined.contains(trimmed))
}

fn combined_output(capture: &yi_tools::CommandCapture) -> String {
    match (capture.stdout.trim_end(), capture.stderr.trim_end()) {
        ("", "") => String::new(),
        (out, "") => out.to_owned(),
        ("", err) => err.to_owned(),
        (out, err) => format!("{out}\n{err}"),
    }
}

fn bound_output(output: &str, command: &str, cwd: &Path) -> String {
    if output.len() <= MAX_OUTPUT_BYTES {
        return output.to_owned();
    }
    let total = output.len();
    let next = yi_tools::rerun("bash", &crate::goal::rerun_in(cwd, command), "watcher.log");
    let row = |kept| {
        cut_row(
            kept,
            total,
            "bytes kept",
            "MAX_OUTPUT_BYTES",
            MAX_OUTPUT_BYTES,
            &next,
        )
    };
    let room = row(total).len().saturating_add(1);
    let budget = MAX_OUTPUT_BYTES.saturating_sub(room);
    let mut from = output.len().saturating_sub(budget);
    while from < output.len() && !output.is_char_boundary(from) {
        from = from.saturating_add(1);
    }
    let tail = output.get(from..).unwrap_or_default();
    format!("{}\n{tail}", row(tail.len()))
}

fn last_progress_line(text: &str) -> Option<String> {
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let trimmed: String = line.chars().take(MAX_PROGRESS_CHARS).collect();
    if line.chars().count() > MAX_PROGRESS_CHARS {
        Some(format!("{trimmed}…"))
    } else {
        Some(trimmed)
    }
}

/// Changes of observation a watcher keeps: a wake's card draws a row for each, and a watcher
/// that runs for days must not grow its stored record without bound.
const CHANGES_KEPT: usize = 32;

pub fn probe_once(
    watcher: &mut WatcherJob,
    cwd: &Path,
    checker: &crate::goal::Checker,
    now_ms: u64,
) -> Option<WatcherTrigger> {
    let timeout_ms = watcher.spec.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    watcher.last_probe_at = Some(now_ms);
    watcher.probe_count = watcher.probe_count.saturating_add(1);

    let capture = match crate::goal::ShellCheck::new(&watcher.spec.probe, cwd, checker)
        .within(timeout_ms)
        .run()
    {
        Ok(capture) => capture,
        Err(error) => {
            watcher.transient_errors = watcher.transient_errors.saturating_add(1);
            watcher.last_error = Some(format!("probe did not run: {error}"));
            let last = watcher.last_output.clone().unwrap_or_default();
            return timed_out(watcher, now_ms, last);
        }
    };

    let combined = combined_output(&capture);
    let bounded = bound_output(&combined, &watcher.spec.probe, cwd);
    watcher.last_output = Some(bounded.clone());
    if let Some(why) = is_transient_error(capture.exit_code, capture.cancelled, &capture.stderr) {
        watcher.transient_errors = watcher.transient_errors.saturating_add(1);
        watcher.last_error = Some(why);
        return timed_out(watcher, now_ms, bounded);
    }

    let succeeded = match &watcher.spec.success {
        None => capture.exit_code == Some(0),
        Some(expr) => matches_condition(expr, cwd, capture.exit_code, &capture.stdout, &combined)
            .unwrap_or(false),
    };
    if succeeded {
        watcher.last_error = None;
        let reason = match &watcher.spec.success {
            None => "probe exited 0".to_owned(),
            Some(expr) => format!("success condition matched ({expr})"),
        };
        return Some(finish(watcher, WatcherTrigger::Succeeded, reason, bounded));
    }

    if let Some(expr) = &watcher.spec.fail
        && matches_condition(expr, cwd, capture.exit_code, &capture.stdout, &combined)
            .unwrap_or(false)
    {
        watcher.last_error = None;
        let reason = format!("failure condition matched ({expr})");
        return Some(finish(watcher, WatcherTrigger::Failed, reason, bounded));
    }

    let stderr_line = capture
        .stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| {
            line.trim()
                .chars()
                .take(MAX_PROGRESS_CHARS)
                .collect::<String>()
        });
    match (capture.exit_code, capture.stdout.trim().is_empty()) {
        (Some(code), true) if code != 0 => {
            let seen = match stderr_line {
                Some(line) => format!("exit {code}: {line}"),
                None => format!("exit {code}"),
            };
            let again = watcher.last_error.as_deref() == Some(seen.as_str());
            watcher.repeat_failures = if again {
                watcher.repeat_failures.saturating_add(1)
            } else {
                1
            };
            watcher.last_error = Some(seen);
        }
        _ => {
            watcher.repeat_failures = 0;
            watcher.last_error = None;
        }
    }
    if watcher.repeat_failures >= REPEAT_FAILURES_LIMIT
        && let Some(seen) = watcher.last_error.clone()
    {
        let reason = format!(
            "the probe failed the same way {} probes in a row ({seen}); if that is the state you are waiting out, arm it again",
            watcher.repeat_failures
        );
        return Some(finish(watcher, WatcherTrigger::Failed, reason, bounded));
    }

    if let Some(fail_cmd) = &watcher.spec.fail_probe {
        match crate::goal::ShellCheck::new(fail_cmd, cwd, checker)
            .within(timeout_ms)
            .run()
        {
            Ok(fail_cap) => {
                let fail_combined = combined_output(&fail_cap);
                if let Some(why) =
                    is_transient_error(fail_cap.exit_code, fail_cap.cancelled, &fail_combined)
                {
                    watcher.transient_errors = watcher.transient_errors.saturating_add(1);
                    watcher.last_error = Some(format!("fail_probe {why}"));
                    return timed_out(watcher, now_ms, bounded);
                }
                if fail_cap.exit_code == Some(0) {
                    let fail_out = bound_output(&fail_combined, fail_cmd, cwd);
                    let out = if fail_out.is_empty() {
                        bounded
                    } else {
                        fail_out
                    };
                    return Some(finish(
                        watcher,
                        WatcherTrigger::Failed,
                        "failure probe exited 0".to_owned(),
                        out,
                    ));
                }
            }
            Err(error) => {
                watcher.transient_errors = watcher.transient_errors.saturating_add(1);
                watcher.last_error = Some(format!("fail_probe did not run: {error}"));
                return timed_out(watcher, now_ms, bounded);
            }
        }
    }

    let progress = match &watcher.spec.progress {
        Some(prog_cmd) => {
            match crate::goal::ShellCheck::new(prog_cmd, cwd, checker)
                .within(timeout_ms)
                .run()
            {
                Ok(prog_cap) if prog_cap.exit_code == Some(0) && !prog_cap.cancelled => {
                    last_progress_line(&prog_cap.stdout)
                }
                _ => None,
            }
        }
        None => last_progress_line(&capture.stdout),
    };

    if let Some(line) = progress {
        if watcher.last_progress.as_deref() != Some(line.as_str()) {
            let (at, saw, extra) = (now_ms, line.clone(), serde_json::Map::new());
            watcher
                .changes
                .push(yi_types::schedule::WatcherChange { at, saw, extra });
            let over = watcher.changes.len().saturating_sub(CHANGES_KEPT);
            watcher.changes.drain(..over);
            watcher.changed = watcher.changed.saturating_add(1);
            watcher.last_progress = Some(line);
            watcher.last_progress_at = Some(now_ms);
        }
    } else if watcher.last_progress_at.is_none() {
        watcher.last_progress_at = Some(now_ms);
    }

    if let Some(stall_ms) = watcher.spec.stall_ms
        && let Some(since) = watcher.last_progress_at
        && now_ms.saturating_sub(since) >= stall_ms
    {
        let span = format_duration_ms(now_ms.saturating_sub(since));
        let reason = match &watcher.last_progress {
            Some(last) => format!("no progress change for {span} (last: {last})"),
            None => format!("no progress output for {span}"),
        };
        return Some(finish(watcher, WatcherTrigger::Stalled, reason, bounded));
    }

    timed_out(watcher, now_ms, bounded)
}

/// Incident: the limit was read only after a probe that ran clean, so a watch on a host that
/// stayed down probed for as long as its store lived. Every way out of a probe reads it.
fn timed_out(watcher: &mut WatcherJob, now_ms: u64, output: String) -> Option<WatcherTrigger> {
    let (limit, started) = (watcher.limit_ms?, watcher.started_at?);
    (now_ms.saturating_sub(started) >= limit).then(|| {
        let reason = format!("not met within {}", format_duration_ms(limit));
        finish(watcher, WatcherTrigger::TimedOut, reason, output)
    })
}

fn finish(
    watcher: &mut WatcherJob,
    trigger: WatcherTrigger,
    reason: String,
    output: String,
) -> WatcherTrigger {
    watcher.last_output = (!output.is_empty()).then_some(output);
    watcher.triggered = Some(trigger.clone());
    watcher.trigger_reason = Some(reason);
    trigger
}

pub fn sync_todo_progress(todos: &TodoStore, label: &TodoLabel, progress: &str) {
    let unchanged = todos.list().items().any(|item| {
        item.label == *label
            && matches!(item.state, TodoState::Blocked { .. })
            && item.extra.get(WATCH_PROGRESS_KEY).and_then(Value::as_str) == Some(progress)
    });
    if unchanged {
        return;
    }
    todos.replace_with(
        |list| {
            let mut next = list.clone();
            let mut changed = false;
            next.for_each_mut(|item| {
                if item.label == *label && matches!(item.state, TodoState::Blocked { .. }) {
                    item.extra.insert(
                        WATCH_PROGRESS_KEY.to_owned(),
                        Value::String(progress.to_owned()),
                    );
                    changed = true;
                }
            });
            changed.then_some(next)
        },
        WATCHER_ACTOR,
    );
}

pub(crate) fn fire_with_hooks(
    todos: &TodoStore,
    store: Option<&JobStore>,
    job: &Job,
    checker: Option<&crate::goal::Checker>,
) -> Result<Fired, String> {
    let Some(mut watcher) = job.watcher.clone() else {
        return Ok(Fired::Idle);
    };
    let default_checker = crate::goal::Checker::default();
    let checker = checker.unwrap_or(&default_checker);
    let now_ms = yi_session::now_ms();
    let wake = probe_once(&mut watcher, Path::new(&job.cwd), checker, now_ms);

    if let Some(store) = store {
        let updated = watcher.clone();
        store.mutate(|state| {
            if let Some(stored) = state.jobs.iter_mut().find(|j| j.id == job.id) {
                stored.watcher = Some(updated);
                stored.updated_at = now_ms;
            }
        });
    }

    if let (Some(label), Some(progress)) = (&job.unblocks, &watcher.last_progress) {
        sync_todo_progress(todos, label, progress);
    }

    let Some(trigger) = wake else {
        return Ok(Fired::Idle);
    };
    let inner = match &job.unblocks {
        Some(label) => clock::unblock(todos, job, label, WATCHER_ACTOR)?,
        // A watch no todo waits on has nothing to hold: it fired, and that ends it.
        None => Fired::Idle,
    };
    let text = render_wake(job, &inner, &trigger, &watcher, now_ms);
    Ok(Fired::Delivered(
        Box::new(inner),
        text,
        Some(Box::new(watcher)),
    ))
}

pub fn render_wake(
    job: &Job,
    inner: &Fired,
    trigger: &WatcherTrigger,
    watcher: &WatcherJob,
    now_ms: u64,
) -> String {
    let todo_attr = job
        .unblocks
        .as_ref()
        .map(|label| format!(" todo=\"{label}\""))
        .unwrap_or_default();
    let state_note = match inner {
        Fired::Unblocked(label) => format!("unblocked todo {label}"),
        Fired::Held(why) => format!("left todo blocked ({why})"),
        _ => "watcher completed".to_owned(),
    };
    let elapsed = format_duration_ms(now_ms.saturating_sub(job.created_at));
    let mut meta = format!(
        "trigger={} · elapsed={} · probes={}",
        trigger.as_str(),
        elapsed,
        watcher.probe_count
    );
    if watcher.transient_errors > 0 {
        meta.push_str(&format!(
            " · transient_retries={}",
            watcher.transient_errors
        ));
    }
    let output = watcher.last_output.as_deref().unwrap_or_default();
    let reason = watcher.trigger_reason.as_deref().unwrap_or_default();
    let body = match &watcher.last_progress {
        Some(progress) => format!("reason: {reason}\nlast_progress: {progress}\n{output}"),
        None => format!("reason: {reason}\n{output}"),
    };
    let output_block = if body.trim().is_empty() {
        String::new()
    } else {
        let fence = super::channel::backtick_fence(&body);
        format!("\n{fence}text\n{body}\n{fence}")
    };
    format!(
        "<watcher job=\"{}\" trigger=\"{}\"{todo_attr}>{state_note}. {meta}</watcher>{output_block}",
        job.id,
        trigger.as_str()
    )
}

pub fn render_list(jobs: &[&Job], now_ms: u64) -> String {
    if jobs.is_empty() {
        return "No watchers.".to_owned();
    }
    jobs.iter()
        .map(|job| render_row(job, now_ms))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_row(job: &Job, now_ms: u64) -> String {
    let status = match &job.status {
        JobStatus::Active => "active",
        JobStatus::Paused => "paused",
        JobStatus::Completed => job
            .watcher
            .as_ref()
            .and_then(|w| w.triggered.as_ref())
            .map_or("completed", WatcherTrigger::as_str),
        JobStatus::Cancelled => "cancelled",
        JobStatus::Other(other) => other.as_str(),
    };
    let todo = job
        .unblocks
        .as_ref()
        .map_or("(detached)", TodoLabel::as_str);
    let interval = job
        .schedule
        .interval_ms
        .map(format_duration_ms)
        .unwrap_or_else(|| job.schedule.expression.clone());
    let mut parts = vec![format!("{} [{status}] {todo} (every {interval})", job.id)];
    if let Some(w) = &job.watcher {
        if let Some(progress) = &w.last_progress {
            parts.push(format!("progress: {progress}"));
        }
        if job.status == JobStatus::Active
            && job
                .last_skipped_at
                .is_some_and(|held| w.last_probe_at.is_none_or(|probed| held > probed))
        {
            parts.push(
                "ticks held while the session is busy; probing resumes when its turn ends"
                    .to_owned(),
            );
        }
        if let Some(at) = w.last_probe_at {
            let ago = format_duration_ms(now_ms.saturating_sub(at));
            parts.push(format!("last probe: {ago} ago (probes: {})", w.probe_count));
        } else {
            parts.push("last probe: pending".to_owned());
        }
        if w.transient_errors > 0 {
            parts.push(format!("transient retries: {}", w.transient_errors));
        }
        if let Some(err) = &w.last_error {
            parts.push(format!("last error: {err}"));
        }
        if let Some(reason) = &w.trigger_reason {
            parts.push(format!("triggered: {reason}"));
        }
    }
    if job.status == JobStatus::Active
        && let Some(next) = job.next_run_at
    {
        parts.push(format!("next: {}", local_time(next)));
    }
    parts.join(" · ")
}

pub fn render_detail(job: &Job, now_ms: u64) -> String {
    let mut lines = vec![render_row(job, now_ms)];
    lines.push(format!("session: {} · cwd: {}", job.session_id, job.cwd));
    if let Some(w) = &job.watcher {
        lines.push(format!("probe: {}", w.spec.probe));
        if let Some(success) = &w.spec.success {
            lines.push(format!("success: {success}"));
        }
        if let Some(fail) = &w.spec.fail {
            lines.push(format!("fail: {fail}"));
        }
        if let Some(fail_probe) = &w.spec.fail_probe {
            lines.push(format!("fail_probe: {fail_probe}"));
        }
        if let Some(progress_cmd) = &w.spec.progress {
            lines.push(format!("progress_cmd: {progress_cmd}"));
        }
        if let Some(stall_ms) = w.spec.stall_ms {
            lines.push(format!("stall: {}", format_duration_ms(stall_ms)));
        }
        if let Some(out) = &w.last_output
            && !out.is_empty()
        {
            lines.push(format!("last output:\n{out}"));
        }
    }
    lines.join("\n")
}

impl HeartbeatService {
    pub fn watch_jobs(&self) -> Vec<Job> {
        let owner = self.session_id();
        self.store()
            .snapshot()
            .jobs
            .into_iter()
            .filter(|job| job.session_id == owner && job.watcher.is_some())
            .collect()
    }

    pub fn cancel_watcher(&self, id: &str, now_ms: u64) -> Result<String, String> {
        if cancel_in(&self.store(), id, Some(&self.session_id()), now_ms) {
            Ok(format!("Cancelled watcher {id}."))
        } else {
            Err(format!("no watcher with id {id:?} in this session"))
        }
    }

    pub fn check_watcher_now(
        &self,
        id: &str,
        todos: Option<&TodoStore>,
        checker: &crate::goal::Checker,
        now_ms: u64,
    ) -> Result<String, String> {
        let owner = self.session_id();
        let job = self
            .store()
            .snapshot()
            .jobs
            .into_iter()
            .find(|job| job.id == id && job.session_id == owner && job.watcher.is_some())
            .ok_or_else(|| format!("no watcher with id {id:?} in this session"))?;
        if !matches!(job.status, JobStatus::Active | JobStatus::Paused) {
            let status = serde_json::to_value(&job.status).unwrap_or_default();
            return Err(format!(
                "watcher {id} is {}: a stopped watcher's probe is not run",
                status.as_str().unwrap_or("stopped")
            ));
        }
        let (wake, updated_job) = check_in(&self.store(), job, checker, now_ms);
        if let (Some(todos), Some(label), Some(progress)) = (
            todos,
            &updated_job.unblocks,
            updated_job
                .watcher
                .as_ref()
                .and_then(|w| w.last_progress.as_ref()),
        ) {
            sync_todo_progress(todos, label, progress);
        }
        let reason = updated_job
            .watcher
            .as_ref()
            .and_then(|w| w.trigger_reason.as_deref())
            .unwrap_or_default();
        match wake {
            Some(trigger) => Ok(format!(
                "Watcher {id} triggered ({}): {reason}\n{}",
                trigger.as_str(),
                render_row(&updated_job, now_ms)
            )),
            None => Ok(render_row(&updated_job, now_ms)),
        }
    }
}

pub fn cancel_in(store: &JobStore, id: &str, owner: Option<&str>, now_ms: u64) -> bool {
    store.mutate(|state| {
        let Some(job) = state.jobs.iter_mut().find(|job| {
            job.id == id
                && owner.is_none_or(|owner| job.session_id == owner)
                && job.watcher.is_some()
        }) else {
            return false;
        };
        job.status = JobStatus::Cancelled;
        job.next_run_at = None;
        job.updated_at = now_ms;
        true
    })
}

pub fn check_in(
    store: &JobStore,
    job: Job,
    checker: &crate::goal::Checker,
    now_ms: u64,
) -> (Option<WatcherTrigger>, Job) {
    let Some(mut watcher) = job.watcher.clone() else {
        return (None, job);
    };
    let wake = probe_once(&mut watcher, Path::new(&job.cwd), checker, now_ms);
    let updated = store.mutate(|state| {
        let stored = state.jobs.iter_mut().find(|j| j.id == job.id)?;
        stored.watcher = Some(watcher);
        stored.updated_at = now_ms;
        if wake.is_some() {
            stored.next_run_at = Some(now_ms);
        }
        Some(stored.clone())
    });
    (wake, updated.unwrap_or(job))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use yi_kernel::client::HostHandlers;
    use yi_types::plan::doc::BlockedOn;

    use super::*;
    use crate::scratch::Scratch;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn spec(probe: &str) -> WatcherSpec {
        WatcherSpec {
            probe: probe.to_owned(),
            every_ms: Some(60_000),
            timeout_ms: Some(5_000),
            success: None,
            fail: None,
            fail_probe: None,
            progress: None,
            stall_ms: None,
            extra: serde_json::Map::new(),
        }
    }

    /// Dies with a scheduled poll stored only on a state change: `yi watch show` then reads an
    /// idle watcher's probe count and last probe time from before its latest poll.
    #[test]
    fn an_idle_scheduled_poll_stores_its_probe_count_and_time() -> TestResult {
        let dir = Scratch::new("watcher-idle-poll")?;
        let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
        let service = HeartbeatService::new(Arc::clone(&store), dir.to_string_lossy().into_owned());
        service.bind_session("sess-idle".to_owned());
        let watch = BlockedOn::Watch(Box::new(spec("exit 1")));
        service.arm(&[(None, TodoLabel::new("remote eval")?, watch)]);
        let todos = TodoStore::new(Arc::new(|| None), "agent");
        let stored = || {
            store
                .snapshot()
                .jobs
                .into_iter()
                .find(|job| job.watcher.is_some())
        };
        let job = stored().ok_or("watcher not armed")?;
        fire_with_hooks(&todos, Some(&store), &job, None)?;
        let job = stored().ok_or("watcher gone")?;
        let first = job.watcher.as_ref().and_then(|w| w.last_probe_at);
        fire_with_hooks(&todos, Some(&store), &job, None)?;
        let watcher = stored().and_then(|job| job.watcher).ok_or("watcher gone")?;
        assert_eq!(watcher.probe_count, 2, "{watcher:?}");
        assert!(
            first.is_some() && watcher.last_probe_at >= first,
            "{watcher:?}"
        );
        Ok(())
    }

    /// Dies with a manual check probing under the default checker: a probe the session's
    /// PreToolUse hook denies runs anyway.
    #[tokio::test]
    async fn a_manual_check_probes_under_the_session_hooks() -> TestResult {
        let dir = Scratch::new("watcher-check-hooked")?;
        let deny = dir.join("deny.sh");
        std::fs::write(
            &deny,
            "#!/bin/sh\nprintf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"no probes here\"}}'\n",
        )?;
        let checker = crate::schedule::hooked_checker(&dir, &format!("sh '{}'", deny.display()))?;
        let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
        let service = Arc::new(
            HeartbeatService::new(Arc::clone(&store), dir.to_string_lossy().into_owned())
                .with_checker(checker),
        );
        service.bind_session("sess-hooked".to_owned());
        let mut registry = crate::kernel::HostRegistry::default();
        service.register(&mut registry);
        let marker = dir.join("probed");
        let probe = json!({"probe": format!("touch '{}'", marker.display())});
        let created = registry
            .dispatch(
                "rlm_watch.create",
                probe.as_object().cloned().unwrap_or_default(),
            )
            .ok_or("no create handler")?
            .await?;
        let id = created
            .get("watcher")
            .and_then(|w| w.get("id"))
            .and_then(Value::as_str)
            .ok_or("missing watcher id")?
            .to_owned();
        let checked = registry
            .dispatch(
                "rlm_watch.check",
                json!({"id": id}).as_object().cloned().unwrap_or_default(),
            )
            .ok_or("no check handler")?
            .await?;
        assert!(!marker.exists(), "a hook-denied probe ran: {checked:?}");
        let error = checked
            .get("watcher")
            .and_then(|job| job.get("watcher"))
            .and_then(|w| w.get("lastError"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(error.contains("hook refused"), "{checked:?}");
        Ok(())
    }
}
