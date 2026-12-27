//! What a test in an open file is marked with: how it stood last, and what a press here changed.

use std::collections::BTreeMap;

use super::{Bench, Found, Mark, RunState, Test, TestRun, TestState, TestsAsk, TestsOf, UNBUILT};

impl Bench {
    /// Whether a run of the test `name` of `path` was asked for here and the host has not said yet
    /// that it began.
    fn sent(&self, path: &str, name: &str) -> bool {
        let is = |ask: &TestsAsk| match ask {
            TestsAsk::Run(TestsOf::One {
                path: of,
                name: one,
            }) => of == path && one == name,
            _ => false,
        };
        !self.going() && self.pressed.iter().chain(self.out.values()).any(is)
    }

    /// Whether the last run was of `test` of the file `path` and came to nothing, which the host
    /// leaves the state from before with.
    fn missed(&self, path: &str, test: &Test) -> bool {
        let of_it = |run: &TestRun| match run.what.as_str() {
            _ if !test.missed => test.run == run.id && !test.state.finished(),
            "all tests" => true,
            "failed tests" => test.state == TestState::Failed,
            what => what == path || what == test.name,
        };
        let ended = |run: &&TestRun| run.state == RunState::Done && run.why.is_some();
        self.run.as_ref().filter(ended).is_some_and(of_it)
    }

    /// Why the last run gave the tests of `path` no result, for the file itself to say: a run
    /// that did not build, or a press that was refused.
    #[must_use]
    pub fn unmade(&self, path: &str) -> Option<String> {
        if let Some(said) = self.said().filter(|_| self.synced) {
            return Some(said.to_owned());
        }
        let file = self.files.iter().find(|file| file.path == path)?;
        let missed = file.tests.iter().any(|test| self.missed(path, test));
        missed.then(|| self.headline())
    }

    /// Each test `found` in the text of `path` on screen with the state the list has for it, that
    /// of an earlier text where this one is `unsaved`. One the last run did not build failed.
    #[must_use]
    pub fn marks(&self, path: &str, found: Vec<Found>, unsaved: bool) -> Vec<Mark> {
        let file = (self.files).binary_search_by(|file| file.path.as_str().cmp(path));
        let file = file.ok().and_then(|at| self.files.get(at));
        let held: BTreeMap<&str, &Test> = (file.iter().flat_map(|file| &file.tests))
            .map(|test| (test.name.as_str(), test))
            .collect();
        let why = self.run.as_ref().and_then(|run| run.why.as_deref());
        let unbuilt = |test: &&Test| why == Some(UNBUILT) && self.missed(path, test);
        (found.into_iter())
            .map(|found| {
                let test = held.get(found.name.as_str()).copied();
                let failed = test.is_some_and(|test| unbuilt(&test));
                let state = match test {
                    _ if self.sent(path, &found.name) => TestState::Queued,
                    _ if failed => TestState::Failed,
                    test => test.map(|test| test.state.clone()).unwrap_or_default(),
                };
                let old = test.is_some_and(|test| test.old && !failed) || unsaved;
                let old = old && state.finished();
                Mark { found, state, old }
            })
            .collect()
    }
}
