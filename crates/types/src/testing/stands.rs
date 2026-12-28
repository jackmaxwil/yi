//! How a session's tests stand, and why a press was refused, in the words every app shows.

use serde_json::Value;

use super::{Bench, RunState, Test, TestRun, TestRunner, TestState, took};

impl TestRunner {
    /// Why it cannot be started, where it is not there.
    #[must_use]
    pub fn wanting(&self) -> Option<String> {
        let install = self.missing.as_deref()?;
        let place = match self.dir.as_str() {
            "" => String::new(),
            dir => format!(" for {dir}"),
        };
        let name = &self.name;
        Some(format!(
            "{name} is not installed{place}. To install it: {install}"
        ))
    }
}

impl Bench {
    /// Each runner that is not there, but for one that a refusal just named.
    pub fn wanting(&self) -> impl Iterator<Item = String> {
        let said = |words: &String| self.said() != Some(words);
        self.runners
            .iter()
            .filter_map(TestRunner::wanting)
            .filter(said)
    }

    /// Says why a press came to nothing: one an app could not send is said as one a host refused.
    pub fn refuse(&mut self, why: &str) {
        self.say(Some(why.to_owned()));
    }

    /// The results of the last run, after the failures no run has put right since.
    #[must_use]
    pub fn tally(&self) -> String {
        let words = self.counts.words();
        if !self.failed || words.is_empty() {
            return words;
        }
        let id = self.run.as_ref().map_or(0, |run| run.id);
        let failed = |test: &&Test| test.run != id && test.state == TestState::Failed;
        let earlier = self.files.iter().map(|file| {
            let cased = file.cased();
            let failed = file.tests.iter().filter(failed);
            failed
                .filter(|test| !cased.contains(test.name.as_str()))
                .count()
        });
        match earlier.sum::<usize>() {
            0 => words,
            earlier => format!("{earlier} failed earlier · {words}"),
        }
    }

    /// Whether the last run ended well, with nothing said against it, and leaves no failure of an
    /// earlier one.
    #[must_use]
    pub fn passed(&self) -> bool {
        let good = |run: &TestRun| run.state == RunState::Done && run.problems.is_empty();
        self.run.as_ref().is_some_and(good) && self.counts.passed > 0 && !self.failed
    }

    /// The command of the run that goes on, or of the last one, as it was started.
    #[must_use]
    pub fn command(&self) -> Option<&str> {
        let command = self.run.as_ref().map(|run| run.command.as_str());
        command.filter(|command| !command.is_empty())
    }

    /// How the last run stands, or what there is to run, in the words every app shows.
    #[must_use]
    pub fn headline(&self) -> String {
        let counts = self.tally();
        let Some(run) = &self.run else {
            let plural = |count: usize, one: &str| match count {
                1 => format!("1 {one}"),
                _ => format!("{count} {one}s"),
            };
            return match (self.synced, self.total) {
                (false, _) if self.said.is_some() && self.out.is_empty() && !self.due => {
                    "No tests listed".to_owned()
                }
                (false, _) => "Looking for tests…".to_owned(),
                (true, 0) if self.runners.is_empty() => "No tests found in this folder".to_owned(),
                (true, total) => {
                    [plural(total, "test"), plural(self.files.len(), "file")].join(" in ")
                }
            };
        };
        let took = took(run.ms);
        let quiet = self.counts.passed == 0 && self.counts.failed == 0;
        match &run.state {
            // Before the first result a runner is building, and its own last line says what.
            RunState::Running if !quiet => counts,
            RunState::Running | RunState::Listing => {
                let mut rows = run.log.lines().rev().map(str::trim);
                let last = rows.find(|row| !row.is_empty());
                last.unwrap_or("Starting…").to_owned()
            }
            RunState::Stopped if counts.is_empty() => "Stopped".to_owned(),
            RunState::Stopped => format!("Stopped · {counts}"),
            RunState::Done | RunState::Other(_) => {
                let said = match (&run.why, counts.is_empty()) {
                    (Some(why), true) => why.clone(),
                    (Some(why), false) => format!("{counts} · {why}"),
                    (None, true) => format!("Done in {took}"),
                    (None, false) => format!("{counts} in {took}"),
                };
                match run.left_out {
                    0 => said,
                    left => format!("{said} · {left} not part of this run"),
                }
            }
        }
    }
}

/// Why a host refused, in the words every app shows; a host older than the verb has no such method.
#[must_use]
pub fn refusal(error: &Value) -> String {
    const METHOD_NOT_FOUND: i64 = -32601;
    match error.get("code").and_then(Value::as_i64) {
        Some(METHOD_NOT_FOUND) => {
            "This Yi is too old to run tests. Update Yi there, then try again.".to_owned()
        }
        _ => (error.get("message").and_then(Value::as_str))
            .unwrap_or("Yi gave no reason.")
            .to_owned(),
    }
}
