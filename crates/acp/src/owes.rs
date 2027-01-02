//! What a session and a worker still owe: one table, asked before a session is unloaded, before a
//! worker is replaced, and before an idle one ends.

use std::sync::Arc;

use yi_types::subagent::ChildStatus;

use crate::{AcpState, SessionHandle};

/// Who asks, each one a column of [`Reason::row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reader {
    /// An idle session leaves memory; its worker stays.
    Unload,
    /// Another worker takes the same sessions on, at once.
    Upgrade,
    WorkerExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    Turn,
    Prompt,
    Ask,
    Child,
    Tests,
    Debugger,
    Starting,
    Title,
    /// A commit, a push, a merge, or a replace or undo over several files.
    Change,
    Job,
    Kernel,
    /// A running cell, a save in progress, or names a save cannot hold.
    KernelBusy,
    /// Running, or stopped for an unloaded session: either way its host's end removes it.
    Box,
    /// Forked and held by a session that may be resumed; its name goes with the worker.
    Tree,
    Schedule,
}

impl Reason {
    /// Whether it is owed to an unload, an upgrade and a worker's exit.
    const fn row(self) -> [bool; 3] {
        match self {
            Self::Turn
            | Self::Prompt
            | Self::Ask
            | Self::Child
            | Self::Tests
            | Self::Debugger
            | Self::Starting
            | Self::Job
            | Self::KernelBusy => [true, true, true],
            Self::Title | Self::Kernel => [true, false, true],
            Self::Change | Self::Box => [false, true, true],
            Self::Schedule | Self::Tree => [false, false, true],
        }
    }

    pub(crate) const fn owed_to(self, reader: Reader) -> bool {
        let [unload, upgrade, worker] = self.row();
        match reader {
            Reader::Unload => unload,
            Reader::Upgrade => upgrade,
            Reader::WorkerExit => worker,
        }
    }
}

/// What a person said may be lost or carried over, for an upgrade.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Allowed {
    pub(crate) loss: bool,
    pub(crate) carry: bool,
}

type Owed = Vec<(Reason, String)>;

impl SessionHandle {
    fn owes(&self, allowed: Allowed) -> Owed {
        let session = &self.session;
        let owner = session.job_owner();
        let running = session.status() == yi_runtime::Status::Running;
        let children = self.host.children_view();
        let child = (children.iter()).find(|child| child.update.status == ChildStatus::Running);
        let kernel = session.kernel_service();
        let facts = [
            (
                running || session.settling() || self.checks.is_open(),
                Reason::Turn,
                "is running a turn",
            ),
            (
                !crate::update::queued(&self.prompts).is_empty(),
                Reason::Prompt,
                "has a queued prompt",
            ),
            (
                !allowed.carry && session.pending_count() > 0,
                Reason::Prompt,
                "has pending session input",
            ),
            (
                yi_runtime::debug::live(owner),
                Reason::Debugger,
                "is debugging a program",
            ),
            (
                yi_runtime::testing::live(owner),
                Reason::Tests,
                "is running tests",
            ),
            (
                session.choosing(),
                Reason::Starting,
                "waits for a model that loads",
            ),
            (
                Arc::strong_count(&self.drafting) > 1,
                Reason::Title,
                "has a title or a draft being answered",
            ),
            (
                yi_runtime::jobs_running(owner),
                Reason::Job,
                "has a job running",
            ),
            (
                crate::resident::kernel_pins(kernel.as_deref()) || self.host.family_awake(),
                Reason::Kernel,
                "has an awake kernel",
            ),
        ];
        let held = facts.into_iter().filter(|(is, ..)| *is);
        let mut owed: Owed = held.map(|(_, why, said)| (why, said.to_owned())).collect();
        let busy = kernel.map(|kernel| kernel.reload_blockers(allowed.loss));
        let busy = busy.into_iter().flatten();
        owed.extend(busy.map(|said| (Reason::KernelBusy, said.to_owned())));
        owed.extend(child.map(|child| {
            let said = format!("has a running child {}", child.update.id.as_str());
            (Reason::Child, said)
        }));
        owed
    }

    /// Whether dropping the session would stop or lose something, so it stays loaded however idle.
    pub(crate) fn pinned(&self) -> bool {
        let owed = self.owes(Allowed::default());
        owed.iter().any(|(why, _)| why.owed_to(Reader::Unload))
    }
}

impl AcpState {
    /// Every reason `reader` must wait for this worker, named; empty means it may go on.
    pub(crate) fn owes(&self, reader: Reader, allowed: Allowed) -> Vec<String> {
        let mut owed: Owed = (self.building.keys())
            .map(|id| (Reason::Starting, format!("session {id} is still starting")))
            .collect();
        for (id, handle) in &self.sessions {
            let its = handle.owes(allowed).into_iter();
            // Each job is named below, one of no loaded session included.
            let its = its.filter(|(why, _)| *why != Reason::Job);
            owed.extend(its.map(|(why, said)| (why, format!("session {id} {said}"))));
        }
        let jobs = yi_runtime::running_jobs().into_iter();
        owed.extend(jobs.map(|job| (Reason::Job, format!("a job is running: {job}"))));
        let several = "a replace or an undo over several files is running";
        for (held, said) in [
            (&self.changing, several),
            (&self.merging, "a merge is running"),
        ] {
            owed.extend((Arc::strong_count(held) > 1).then(|| (Reason::Change, said.to_owned())));
        }
        owed.extend(yi_runtime::commit::running().into_iter().map(|top| {
            let said = format!("a commit or push is running in {}", top.display());
            (Reason::Change, said)
        }));
        let asks = self.pending.lock();
        let asks = asks.map(|asks| asks.as_ref().is_some_and(|asks| !asks.is_empty()));
        // Invariant: what cannot be told is owed.
        if asks.unwrap_or(true) {
            owed.push((Reason::Ask, "a permission ask is in flight".to_owned()));
        }
        if !allowed.loss {
            let boxes = yi_runtime::place::held(&self.home).into_iter();
            owed.extend(boxes.map(|name| (Reason::Box, format!("the box {name} {BOX}"))));
        }
        let due = yi_runtime::schedule::armed().into_iter();
        owed.extend(due.map(|job| (Reason::Schedule, format!("{job} is still to come due"))));
        let trees = yi_runtime::held_forks().into_iter();
        owed.extend(trees.map(|name| (Reason::Tree, format!("the forked tree {name} is held"))));
        owed.retain(|(why, _)| why.owed_to(reader));
        owed.into_iter().map(|(_, said)| said).collect()
    }
}

/// What a box's blocker ends in, which an upgrade's refusal names a remedy by.
pub(crate) const BOX: &str = "is kept for its session, and would be removed";

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with one cell of the table changed: an exit, an upgrade or an unload that no longer
    /// waits for what it would end, or that waits for good for what it would not.
    #[test]
    fn each_reason_is_owed_to_the_readers_the_design_names() {
        use Reason::*;
        // Unload, upgrade, worker exit, as the design's table has them.
        let table = [
            ("yyy", vec![Turn, Prompt, Ask, Child, Tests, Debugger]),
            ("yyy", vec![Starting, Job, KernelBusy]),
            ("y-y", vec![Title, Kernel]),
            ("-yy", vec![Change, Box]),
            ("--y", vec![Schedule, Tree]),
        ];
        let readers = [Reader::Unload, Reader::Upgrade, Reader::WorkerExit];
        for (cells, reasons) in table {
            for why in reasons {
                for (cell, reader) in cells.chars().zip(readers) {
                    assert_eq!(why.owed_to(reader), cell == 'y', "{why:?} to {reader:?}");
                }
            }
        }
    }

    /// Dies with work of the whole worker that an exit or an upgrade does not see, a box kept for
    /// an unloaded session among it: the worker's end removes it with all it holds.
    #[test]
    fn a_worker_names_what_it_does_outside_its_sessions() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = std::env::temp_dir().join(format!("yi-owes-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let state = crate::resident::tests::state(&root, None);
        let told = |reader: Reader, allowed: Allowed, word: &str| {
            let owed = state.owes(reader, allowed);
            owed.iter().any(|said| said.contains(word))
        };
        let all = [Reader::Upgrade, Reader::WorkerExit];
        let none = Allowed::default();
        let words = ["a merge is running", "a replace or an undo", "the box kept"];
        for word in words {
            assert_eq!(all.map(|reader| told(reader, none, word)), [false; 2]);
        }
        let (merging, changing) = (Arc::clone(&state.merging), Arc::clone(&state.changing));
        assert_eq!(all.map(|reader| told(reader, none, words[0])), [true; 2]);
        assert_eq!(all.map(|reader| told(reader, none, words[1])), [true; 2]);
        drop((merging, changing));
        let at = root.join("home/.yi/place/kept-1");
        std::fs::create_dir_all(&at)?;
        std::fs::write(at.join("owner.pid"), std::process::id().to_string())?;
        std::fs::write(at.join("name"), "kept")?;
        assert_eq!(all.map(|reader| told(reader, none, words[2])), [true; 2]);
        let loss = Allowed {
            loss: true,
            carry: false,
        };
        assert!(!told(Reader::Upgrade, loss, words[2]), "asked for it");
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
