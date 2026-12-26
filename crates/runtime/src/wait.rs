//! The `wait` tool: one verb for waiting on a background job, a probe, a file or the clock. By
//! default the turn ends and the wait's end starts the next one; `hold` keeps the turn open.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use yi_tools::{Tool, ToolContext, ToolOutput, error_output, text_output};
use yi_types::schedule::{WatcherJob, WatcherSpec};

use crate::schedule::{HeartbeatService, adapter, clock, watcher};

const DESCRIPTION: &str = "Wait without holding a process or a poll loop. `on` is `job` or `job://N`, this session's background job; `exec://<command>?every=30s`, a probe, met when `until` holds (unset: when it exits 0); `file://<path>`, met when it exists; `clock://in 2m` or `clock://at <ISO time>`. The turn ends with this call and the wait's end starts your next turn, so call it alone and last; `hold` keeps the turn open instead; a subagent or a run that exits when idle always holds. Guide: read(\"yi://tools/wait\").";

/// The longest a probe or a file is watched when `for` names none: a fuse, so a watch nobody
/// stops ends on its own.
const DEFAULT_LIMIT_MS: u64 = 3_600_000;
const HOLD_SECS: (u64, u64) = (5, 300);
const SOURCES: &str = "job, job://N, exec://<command>?every=30s, file://<path>, clock://in 2m or clock://at <ISO time>";

/// What a `wait` names, read from `on`.
enum Source {
    Job(Option<u64>),
    Probe(String, Option<u64>),
    Clock(String),
}

fn source(on: &str) -> Result<Source, String> {
    let on = on.trim();
    match on.split_once("://") {
        None if on == "job" => Ok(Source::Job(None)),
        Some(("job", number)) => match number.parse() {
            Ok(number) => Ok(Source::Job(Some(number))),
            Err(_) => Err(format!("job://{number} names no job number")),
        },
        Some(("exec", _)) => {
            match adapter::exec_command(on).filter(|command| !command.is_empty()) {
                Some(command) => Ok(Source::Probe(command, adapter::every(on))),
                None => Err("exec:// names no command".to_owned()),
            }
        }
        Some(("file", path)) if !path.is_empty() => Ok(Source::Probe(
            format!("test -e {}", yi_tools::quoted(path)),
            None,
        )),
        Some(("clock", _)) => Ok(Source::Clock(on.to_owned())),
        _ => Err(format!("wait `on` takes {SOURCES}; got {on:?}")),
    }
}

pub struct WaitTool {
    heartbeats: Option<Arc<HeartbeatService>>,
    checker: crate::goal::Checker,
    holds: bool,
}

impl WaitTool {
    pub fn new(heartbeats: Option<Arc<HeartbeatService>>, checker: crate::goal::Checker) -> Self {
        Self {
            heartbeats,
            checker,
            holds: false,
        }
    }

    /// Invariant: nothing wakes a process that exits when its session goes idle, and a child
    /// whose turn ends is reported finished, so there a wait holds the turn.
    pub fn holds(mut self, holds: bool) -> Self {
        self.holds = holds;
        self
    }

    fn service(&self) -> Result<&Arc<HeartbeatService>, String> {
        let none = "this session has no scheduler to arm a wait on; pass hold=<seconds>";
        self.heartbeats.as_ref().ok_or_else(|| none.to_owned())
    }

    /// A job is waited on by the poll `bash` already has; ended, the turn hands over to the
    /// job's own wake.
    fn job(&self, number: Option<u64>, hold: Option<u64>, context: &ToolContext) -> ToolOutput {
        let mut poll = Map::new();
        poll.extend(number.map(|number| ("job".to_owned(), number.into())));
        poll.extend(hold.map(|hold| ("wait".to_owned(), hold.into())));
        let mut output = yi_tools::BashTool::default().execute(poll, context);
        let running = output.result.details.get("running") == Some(&Value::Bool(true));
        if hold.is_none() && running && !output.is_error {
            ended(
                &mut output,
                "End the turn: the job's result starts your next one.",
            );
        }
        output
    }

    fn spec(&self, command: String, every: Option<u64>, until: Option<&str>) -> WatcherSpec {
        WatcherSpec {
            probe: command,
            every_ms: every,
            timeout_ms: None,
            success: until.map(str::to_owned),
            fail: None,
            fail_probe: None,
            progress: None,
            stall_ms: None,
            extra: Map::new(),
        }
    }

    /// Held, the probe runs here until it ends or the hold does; ended, the scheduler runs it
    /// and its trigger wakes the session.
    fn probe(
        &self,
        spec: WatcherSpec,
        limit: u64,
        hold: Option<u64>,
        context: &ToolContext,
    ) -> ToolOutput {
        if let Err(refused) = watcher::validate_spec(&spec) {
            return error_output(refused);
        }
        // Incident: a held wait with no cadence borrowed a long watch's minute, probed once and
        // gave up; held, an unset cadence is the shortest one.
        let unset = match hold {
            Some(_) => watcher::MIN_INTERVAL_MS,
            None => watcher::DEFAULT_INTERVAL_MS,
        };
        let every = spec.every_ms.unwrap_or(unset).max(watcher::MIN_INTERVAL_MS);
        let Some(hold) = hold else {
            let payload = json!({
                "probe": spec.probe, "everyMs": every, "success": spec.success, "limitMs": limit,
                "label": "wait",
            });
            let payload = payload.as_object().cloned().unwrap_or_default();
            let armed = self.service().and_then(|service| {
                let job = service.create_watcher_job(&payload)?;
                service.store().mutate(|state| state.jobs.push(job.clone()));
                Ok(job)
            });
            return match armed {
                Ok(job) => {
                    let mut output = text_output(format!(
                        "[watching every {} for up to {}: {}; rlm.cancel_watcher({:?}) stops it]",
                        watcher::format_duration_ms(every),
                        watcher::format_duration_ms(limit),
                        spec.probe,
                        job.id
                    ));
                    output.result.details = json!({
                        "watch": job.id, "probe": spec.probe, "everyMs": every, "limitMs": limit,
                    });
                    let said = "End the turn: you are woken when it is met or its limit passes.";
                    ended(&mut output, said);
                    output
                }
                Err(refused) => error_output(refused),
            };
        };
        let gate = self.heartbeats.as_ref().and_then(|service| service.gate());
        if let Some(refused) = gate.and_then(|gate| gate(&spec.probe)) {
            return error_output(refused);
        }
        let (began, created) = (Instant::now(), yi_session::now_ms());
        let (hold, every) = (Duration::from_secs(hold), Duration::from_millis(every));
        let mut watch = WatcherJob::new(spec, created).limited(Some(limit), created);
        loop {
            let now = yi_session::now_ms();
            let trigger = watcher::probe_once(&mut watch, &context.cwd, &self.checker, now);
            // Incident: a cadence longer than the hold probed once and said the hold had ended
            // after 0 s; the last probe is the one at the hold's end.
            let left = hold.saturating_sub(began.elapsed());
            if trigger.is_none() && !left.is_zero() && !(context.cancelled)() {
                yi_ai::request::sleep_in_slices(every.min(left), || (context.cancelled)());
                continue;
            }
            let said = match &trigger {
                Some(trigger) => format!(
                    "{}: {}",
                    trigger.shown().1,
                    watch.trigger_reason.as_deref().unwrap_or_default()
                ),
                None => "not met yet: the hold ended, and nothing watches it now".to_owned(),
            };
            let waited = watcher::format_duration_ms(now.saturating_sub(created));
            let printed = watch.last_output.clone().unwrap_or_default();
            let mut output = text_output(format!(
                "[{said} after {waited}, {} probes]\n{printed}",
                watch.probe_count
            ));
            output.result.details = json!({
                "watcher": watch, "createdAt": created, "firedAt": now,
                "waiting": trigger.is_none(),
            });
            return output;
        }
    }

    fn clock(&self, address: &str, hold: Option<u64>, context: &ToolContext) -> ToolOutput {
        let now = yi_session::now_ms();
        let at = match clock::wait_schedule(address, now) {
            Ok((_, at)) => at,
            Err(refused) => return error_output(refused),
        };
        let iso = crate::plan::program::iso(at);
        let Some(hold) = hold else {
            return match self
                .service()
                .and_then(|service| service.wait_until(address))
            {
                Ok(job) => {
                    let mut output = text_output(format!(
                        "[waiting until {iso}: {address}; rlm.unsubscribe({:?}) stops it]",
                        job.id
                    ));
                    output.result.details = json!({ "wait": job.id, "address": address, "at": at });
                    ended(&mut output, "End the turn: that time starts your next one.");
                    output
                }
                Err(refused) => error_output(refused),
            };
        };
        let left = Duration::from_millis(at.saturating_sub(now));
        if left > Duration::from_secs(hold) {
            let away = watcher::format_duration_ms(at.saturating_sub(now));
            let remedy = match self.holds {
                true => format!(
                    "nothing wakes this run, so a wait holds its turn, for {}s at most",
                    HOLD_SECS.1
                ),
                false => "omit hold, and the turn ends until then".to_owned(),
            };
            return error_output(format!(
                "{address} is {away} away, past hold={hold}: {remedy}"
            ));
        }
        yi_ai::request::sleep_in_slices(left, || (context.cancelled)());
        let fired = yi_session::now_ms();
        if fired < at {
            let mut output = text_output(format!(
                "[not met yet: the hold ended before {address} came due at {iso}]"
            ));
            output.result.details = json!({
                "waiting": true, "address": address, "at": at, "createdAt": now, "firedAt": fired,
            });
            return output;
        }
        let mut output = text_output(format!("[{address} came due at {iso}]"));
        output.result.details = json!({ "rang": address, "createdAt": now, "firedAt": fired });
        output
    }
}

/// Marks `output` as the last word of its turn and says so to the model.
fn ended(output: &mut ToolOutput, said: &str) {
    output.result.terminate = Some(true);
    if let Some(details) = output.result.details.as_object_mut() {
        details.insert("detached".to_owned(), Value::Bool(true));
    }
    let row = yi_types::message::Content::Text {
        text: format!("[{said}]"),
        text_signature: None,
    };
    output.result.content.push(row);
}

pub(crate) const GUIDE: &str = DESCRIPTION;

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "required": ["on"],
        "properties": {
            "on": {"type": "string", "description": "What to wait on"},
            "until": {"type": "string", "description": "exec: `exit=0`, `exit!=0`, `regex:<re>`, `json:key=a|b`, or a substring of the output"},
            "for": {"type": "string", "description": "exec, file: a limit, 1h unset; leave unset unless it must watch longer, since a met wait wakes you at once and a short limit wakes you with nothing"},
            "hold": {"type": "integer", "description": "Seconds, 5-300, to keep this turn open"},
        }
    })
}

impl Tool for WaitTool {
    fn name(&self) -> &str {
        "wait"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn schema(&self) -> Value {
        schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> yi_tools::ToolKind {
        yi_tools::ToolKind::Exec
    }

    fn kind_for(&self, input: &Map<String, Value>) -> yi_tools::ToolKind {
        let on = input.get("on").and_then(Value::as_str).unwrap_or_default();
        match source(on) {
            Ok(Source::Probe(..)) | Err(_) => yi_tools::ToolKind::Exec,
            Ok(Source::Job(_) | Source::Clock(_)) => yi_tools::ToolKind::Read,
        }
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        let on = input.get("on").and_then(Value::as_str);
        source(on.ok_or("wait needs `on`")?).map(|_| ())
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        let source = match source(text("on").unwrap_or_default()) {
            Ok(source) => source,
            Err(refused) => return error_output(refused),
        };
        let asked = input.get("hold").and_then(Value::as_u64);
        let hold = asked
            .or(self.holds.then_some(HOLD_SECS.1))
            .map(|secs| secs.clamp(HOLD_SECS.0, HOLD_SECS.1));
        let limit = match text("for").map(watcher::parse_duration_ms) {
            Some(Err(refused)) => return error_output(format!("for: {refused}")),
            Some(Ok(limit)) => limit,
            None => DEFAULT_LIMIT_MS,
        };
        match source {
            Source::Job(number) => self.job(number, hold, context),
            Source::Probe(command, every) => {
                let spec = self.spec(command, every, text("until"));
                self.probe(spec, limit, hold, context)
            }
            Source::Clock(address) => self.clock(&address, hold, context),
        }
    }
}

pub fn wire(
    session: &crate::session::AgentSession,
    wiring: &crate::wiring::RuntimeWiring,
    tools: &mut Vec<Arc<dyn Tool>>,
) {
    let wait = WaitTool::new(session.heartbeat_service(), session.checker());
    tools.push(Arc::new(wait.holds(wiring.exits_idle || wiring.depth > 0)));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};
    use yi_tools::{Tool, ToolContext};

    use super::WaitTool;

    #[test]
    fn a_held_clock_wait_cut_short_says_it_is_not_met() -> Result<(), Box<dyn std::error::Error>> {
        let mut context = ToolContext::new(std::env::temp_dir());
        context.cancelled = Arc::new(|| true);
        let checker = crate::goal::Checker::new(None, crate::wall::Wall::default());
        let Value::Object(input) = json!({"on": "clock://in 2m", "hold": 300}) else {
            return Err("input is not an object".into());
        };
        let output = WaitTool::new(None, checker).execute(input, &context);
        let text: String = output
            .result
            .content
            .iter()
            .filter_map(|row| match row {
                yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains("not met yet"), "{text}");
        assert_eq!(
            output.result.details.get("waiting"),
            Some(&Value::Bool(true))
        );
        Ok(())
    }
}
