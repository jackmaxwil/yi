//! Background jobs as a thread's calls tell of them: what one call says of its job, and
//! which jobs still run.

use serde_json::Value;
use yi_types::job;
pub use yi_types::job::{Standing, Times};
use yi_types::message::{AgentMessage, Attribution, Content, HostSource};
use yi_types::schedule::WatcherJob;
pub use yi_types::schedule::WatcherTrigger;

use crate::ids::Millis;
use crate::reduce::turns::{Body, Message, ToolCall, ToolState, Transcript};

/// What one call, or one arrival, says of a job, in the terms a pane draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobCall {
    pub standing: Standing,
    pub job: Option<u64>,
    /// The command the job runs, on one line; empty when nothing in the thread names it.
    pub command: String,
    /// The wait this call asked for, in milliseconds.
    pub asked: Option<u64>,
    /// The job's own run, limit and the moment it became a job, where its record says them.
    pub times: Option<Times>,
    /// Its result reached the session on its own, with no call waiting on it.
    pub arrived: bool,
}

/// A job still running: its number, its command, when that began and when it is killed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub job: u64,
    pub command: String,
    pub started: Millis,
    pub limit: Millis,
}

fn number(from: &Value, key: &str) -> Option<u64> {
    from.get(key)?.as_u64()
}

fn headline(call: &ToolCall) -> &str {
    let said = call.output.iter().find_map(|block| match block {
        Content::Text { text, .. } => text.lines().next(),
        _ => None,
    });
    said.unwrap_or_default()
}

fn one_line(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A watcher's wake, in the terms a pane draws: how it ended, what it probed, how long it
/// watched, and each time what it saw changed, as milliseconds since it began.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    pub trigger: WatcherTrigger,
    pub probe: String,
    pub reason: String,
    pub elapsed: u64,
    pub probes: u64,
    /// Changes the record no longer holds.
    pub earlier: u64,
    pub changes: Vec<(u64, String)>,
    pub printed: String,
}

impl Message {
    /// This message as a watcher's wake; none unless it carries the watcher's record.
    pub fn watched(&self) -> Option<Watched> {
        let Body::Message(body) = &self.body else {
            return None;
        };
        let AgentMessage::Custom {
            details: Some(details),
            ..
        } = body.as_ref()
        else {
            return None;
        };
        Watched::read(details)
    }
}

impl Watched {
    /// A watch that ended, from the record its wake or a held `wait` carries.
    pub fn read(details: &Value) -> Option<Self> {
        let record: WatcherJob = serde_json::from_value(details.get("watcher")?.clone()).ok()?;
        let (created, fired) = (number(details, "createdAt")?, number(details, "firedAt")?);
        let since = |at: u64| at.saturating_sub(created);
        let kept = u64::try_from(record.changes.len()).unwrap_or(u64::MAX);
        Some(Self {
            trigger: record.triggered?,
            probe: one_line(&record.spec.probe),
            reason: record.trigger_reason.unwrap_or_default(),
            elapsed: since(fired),
            probes: record.probe_count,
            earlier: record.changed.saturating_sub(kept),
            changes: (record.changes.into_iter())
                .map(|change| (since(change.at), change.saw))
                .collect(),
            printed: record.last_output.unwrap_or_default(),
        })
    }
}

impl Transcript {
    /// The call that became `job`: the newest one begun by `by` when no job is named.
    fn starter(&self, job: Option<u64>, by: Option<Millis>) -> Option<&ToolCall> {
        let timed = |call: &&ToolCall| {
            call.details.get("backgrounded").and_then(|v| v.as_bool()) == Some(true) && (by.is_none() || call.started.is_some())
        };
        let starts = self.tools.values().filter(timed);
        let starts =
            starts.filter_map(|call| Some((number(&call.details, "job")?, call.started, call)));
        job::starter(starts, job, by.map(Some)).map(|(_, call)| call)
    }

    /// `call` as a call about a job: a `bash` call that became one or names no command, or a
    /// `wait` on one; none for a command that ran to its end inside its call.
    pub fn job_call(&self, call: &ToolCall) -> Option<JobCall> {
        let own = call.args.get("command").and_then(Value::as_str);
        let on = call.args.get("on").and_then(Value::as_str);
        let numbered = on.and_then(|on| on.strip_prefix("job://")?.parse::<u64>().ok());
        let about = match (call.name.as_str(), on) {
            ("bash", _) => own.is_none() || call.details.get("backgrounded").and_then(|v| v.as_bool()) == Some(true),
            ("wait", Some(on)) => on == "job" || numbered.is_some(),
            _ => false,
        };
        if !about {
            return None;
        }
        let live = matches!(
            call.state,
            ToolState::Queued | ToolState::Asking | ToolState::Running
        );
        let headline = headline(call);
        let standing = Standing::of(&call.args, &call.details, live, headline)?;
        let named = number(&call.details, "job")
            .or_else(|| number(&call.args, "job"))
            .or(numbered);
        // A `wait` holds for `hold` seconds, which the tool clamps as `bash` clamps its `wait`.
        let held = serde_json::json!({ "wait": call.args.get("hold") });
        let asked = job::asked_ms(&call.args).or_else(|| job::asked_ms(&held));
        let starter = self.starter(named, call.started).filter(|_| own.is_none());
        let job = named.or_else(|| number(&starter?.details, "job"));
        let said = (!live && !(call.details.get("backgrounded").and_then(|v| v.as_bool()) == Some(true))).then(|| job::said(headline)).flatten();
        let command = own
            .or_else(|| starter?.args.get("command")?.as_str())
            .filter(|command| job::command_matches(said, || command.lines().next()))
            .or(said);
        Some(JobCall {
            standing,
            job,
            command: one_line(command.unwrap_or_default()),
            asked,
            times: Times::of(&call.details),
            arrived: false,
        })
    }

    /// `message` as a job's result that came on its own, and what the job printed.
    pub fn arrival(&self, message: &Message) -> Option<(JobCall, String)> {
        let Body::Message(body) = &message.body else {
            return None;
        };
        let AgentMessage::User {
            attribution: Attribution::Host(HostSource::Job),
            ..
        } = body.as_ref()
        else {
            return None;
        };
        let text = body.plain_text();
        let (job, code, times, said) = job::arrival(&text)?;
        let starter = self.starter(Some(job), Some(message.at));
        let first = said.lines().next().unwrap_or_default();
        let named = job::said(first);
        let command = starter
            .and_then(|call| call.args.get("command")?.as_str())
            .filter(|command| job::command_matches(named, || command.lines().next()));
        let printed: Vec<&str> = said
            .lines()
            .skip(job::headline_rows(first, command))
            .collect();
        // The headline tells a kill from an exit, as it does for a call's result.
        let record = serde_json::json!({ "exitCode": code });
        let standing = Standing::of(&Value::Null, &record, false, first)?;
        let call = JobCall {
            standing,
            job: Some(job),
            command: one_line(command.or(named).unwrap_or_default()),
            asked: None,
            times,
            arrived: true,
        };
        Some((call, printed.join("\n")))
    }

    /// The jobs still running at `now`, oldest first: each call that became a job which no
    /// later call or arrival says is over, and whose limit has not passed.
    pub fn jobs(&self, now: Millis) -> Vec<Job> {
        // Invariant: job numbers start again in a new process, so an end counts against a job
        // only when it came after that job began.
        let ended = |call: &ToolCall| {
            let said = self.job_call(call).filter(|said| said.standing.over())?;
            Some((said.job?, call.started?))
        };
        let mut over: Vec<(u64, Millis)> = self.tools.values().filter_map(ended).collect();
        let arrived = |message: &Message| Some((self.arrival(message)?.0.job?, message.at));
        over.extend(self.messages.iter().filter_map(arrived));
        let mut jobs: Vec<Job> = self
            .tools
            .values()
            .filter(|call| call.details.get("backgrounded").and_then(|v| v.as_bool()) == Some(true))
            .filter_map(|call| {
                let (job, started) = (number(&call.details, "job")?, call.started?);
                if over
                    .iter()
                    .any(|(ended, at)| *ended == job && *at >= started)
                {
                    return None;
                }
                let limit = number(&call.details, "timeoutSecs")?.saturating_mul(1000);
                Some(Job {
                    job,
                    command: one_line(call.args.get("command")?.as_str()?),
                    started,
                    limit: Millis(started.0.saturating_add(limit)),
                })
            })
            .filter(|job| job.limit > now)
            .collect();
        jobs.sort_by_key(|job| job.started);
        jobs
    }
}
