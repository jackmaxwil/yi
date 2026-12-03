//! A background job as one call shows it, read from the records the bash tool already writes:
//! the terminal and the desktop app say the same thing of the same call.

use serde_json::Value;
pub fn became(details: &Value) -> bool {
    details.get("backgrounded").and_then(Value::as_bool) == Some(true)
}
/// How a job stands at the call that started it, waited on it, stopped it or announced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Waiting,
    Background,
    Running,
    Exited(i64),
    Killed,
    Stopped,
}
const ARRIVAL: &str = "<async_result job=\"";
impl Standing {
    /// Invariant: a typed detail decides wherever the result carries one; the headline is read
    /// only to tell a kill from an exit, which the record gives the same code.
    pub fn of(asked: &Value, details: &Value, live: bool, headline: &str) -> Option<Self> {
        let flag = |from: &Value, key: &str| from.get(key).and_then(Value::as_bool) == Some(true);
        Some(match details.get("exitCode").and_then(Value::as_i64) {
            _ if became(details) => Self::Background,
            _ if live => Self::Waiting,
            _ if flag(details, "running") => Self::Running,
            Some(_) if flag(asked, "kill") => Self::Stopped,
            Some(_) if ending(headline).is_some_and(|(_, how)| how.starts_with("killed (")) => {
                Self::Killed
            }
            Some(code) => Self::Exited(code),
            None => return None,
        })
    }
    pub fn mark(self) -> char {
        match self {
            Self::Waiting | Self::Background | Self::Running => '◷',
            Self::Exited(0) => '●',
            Self::Exited(_) | Self::Killed => '✕',
            Self::Stopped => '■',
        }
    }
    pub fn word(self) -> String {
        let word = match self {
            Self::Waiting => "waiting",
            Self::Background => "in the background",
            Self::Running => "still running",
            Self::Exited(code) => return format!("exit {code}"),
            Self::Killed => "killed",
            Self::Stopped => "stopped",
        };
        word.to_owned()
    }
    /// The job is over: no later call can find it running.
    pub fn over(self) -> bool {
        matches!(self, Self::Exited(_) | Self::Killed | Self::Stopped)
    }
}
/// The wait a call asked for, in milliseconds. The tool clamps a wait to 5-300 s, so this is
/// the wait that ran, not the number the model wrote.
pub fn asked_ms(asked: &Value) -> Option<u64> {
    Some(clamp_secs(asked.get("wait")?.as_u64()?).saturating_mul(1000))
}
pub fn clamp_secs(seconds: u64) -> u64 {
    seconds.clamp(5, 300)
}
/// A job's own times in milliseconds: how long it has run (or ran in all), the limit it is
/// killed at, and how long it ran before it became a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    pub ran: u64,
    pub limit: u64,
    pub after: u64,
}
impl Times {
    /// Read from a result's record: `ranMs`, `timeoutSecs` and `afterMs`. The call that became
    /// the job writes no `ranMs`: it had run about `afterMs` then, the wait it was given.
    pub fn of(details: &Value) -> Option<Self> {
        let count = |key: &str| details.get(key).and_then(Value::as_u64);
        let limit = count("timeoutSecs")?.saturating_mul(1000);
        let after = count("afterMs")?;
        let ran = count("ranMs").unwrap_or(after);
        Some(Self { ran, limit, after })
    }
    pub fn tag(self) -> String {
        let (ran, limit, after) = (self.ran / 1000, self.limit / 1000, self.after / 1000);
        format!(" ran=\"{ran}s\" limit=\"{limit}s\" after=\"{after}s\"")
    }
    /// Read from a wake's tag, ` ran="99s" limit="600s" after="60s"`, each in whole seconds.
    fn tagged(tag: &str) -> Option<Self> {
        let secs = |name: &str| {
            let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
            let secs: u64 = rest.split_once("s\"")?.0.parse().ok()?;
            Some(secs.saturating_mul(1000))
        };
        let (ran, limit, after) = (secs("ran")?, secs("limit")?, secs("after")?);
        Some(Self { ran, limit, after })
    }
}
/// A job's result that reached the session on its own, `<async_result job="7" …>…`: the job,
/// its exit code (-1 for a kill), its times where the tag carries them, and what it said.
pub fn arrival(text: &str) -> Option<(u64, i64, Option<Times>, &str)> {
    let (tag, body) = text.strip_prefix(ARRIVAL)?.split_once('>')?;
    let job: u64 = tag.split_once('"')?.0.parse().ok()?;
    let body = body.strip_suffix("</async_result>").unwrap_or(body);
    let (_, ending) = ending(body).filter(|(number, _)| *number == job)?;
    let code = match ending.strip_prefix("finished (exit ") {
        Some(rest) => rest.split_once(')')?.0.parse().ok()?,
        None if ending.starts_with("killed (") => -1,
        None => return None,
    };
    Some((job, code, Times::tagged(tag), body))
}
/// The wake a finished job sends: `times` is [`Times::tag`], or nothing for a job with none.
pub fn arrival_text(job: u64, times: &str, headline: &str, body: &str) -> String {
    format!("{ARRIVAL}{job}\"{times}>{headline}\n{body}</async_result>")
}
/// How a headline says its job ended, `finished (exit 0): cmd` of `job 7 finished (exit 0): cmd`:
/// read from its own place, since the command after it may hold the same words.
fn ending(headline: &str) -> Option<(u64, &str)> {
    let (number, ending) = headline.strip_prefix("job ")?.split_once(' ')?;
    Some((number.parse().ok()?, ending))
}
/// The command a result's headline names, `job 7 finished (exit 0): cmd`; its first line only.
pub fn said(headline: &str) -> Option<&str> {
    let (job, command) = headline.split_once(": ")?;
    job.starts_with("job ").then_some(command)
}
pub fn said_for_call(headline: &str, live: bool, became: bool) -> Option<&str> {
    (!live && !became).then(|| said(headline)).flatten()
}
pub fn command_matches<T: AsRef<str>>(
    said: Option<&str>,
    first: impl FnOnce() -> Option<T>,
) -> bool {
    said.is_none_or(|said| first().is_some_and(|first| said == first.as_ref()))
}
/// Invariant: job numbers start again in a new process, so a call about `job` (the newest job
/// when none is named) belongs to the newest start no later than `by`.
pub fn starter<A: Ord, T>(
    starts: impl IntoIterator<Item = (u64, A, T)>,
    job: Option<u64>,
    by: Option<A>,
) -> Option<(u64, T)> {
    starts
        .into_iter()
        .filter(|(number, _, _)| job.is_none_or(|job| job == *number))
        .filter(|(_, at, _)| by.as_ref().is_none_or(|by| at <= by))
        .max_by(|a, b| a.1.cmp(&b.1))
        .map(|(number, _, start)| (number, start))
}
/// How many of a result's first lines are its headline: one, or as many as the command has
/// when `first` ends with the command's first line, since the headline carries it whole.
pub fn headline_rows(first: &str, command: Option<&str>) -> usize {
    command
        .filter(|command| first.ends_with(command.split('\n').next().unwrap_or_default()))
        .map_or(1, |command| command.split('\n').count())
}
