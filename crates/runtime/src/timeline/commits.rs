//! The commits that changed one file, its renames followed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use yi_tools::{CommandCapture, Object};
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::url::GIT;

use super::{COMMITS, Change, LOG_WAIT, Name, Timeline, address};

/// Git's output for a thousand commits of one path, each a few hundred bytes.
const LOG_CAP: usize = 4 << 20;
/// Files whose log is kept until a commit lands, so each page of one list does not ask again.
const LOGS: usize = 16;

type Logs = HashMap<(PathBuf, String), (String, Arc<CommandCapture>)>;

impl Timeline {
    /// The commits of the newest of `names` git has any of, while it was the file's.
    pub(super) fn commits(&self, names: &[Name], notes: &mut Vec<String>) -> Vec<Change> {
        for (name, until) in names {
            let mut found = self.commits_of(name, notes);
            found.retain(|commit| commit.row.at < *until);
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    fn log(&self, name: &str) -> Result<Arc<CommandCapture>, String> {
        static HELD: Mutex<Option<Logs>> = Mutex::new(None);
        let lock = || HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let head = crate::lane::capture(&self.top, "git", &["rev-parse", "HEAD"], LOG_WAIT);
        let key = (self.top.clone(), name.to_owned());
        if let (Ok(head), Some(logs)) = (&head, lock().as_ref())
            && let Some((_, log)) = logs.get(&key).filter(|(at, _)| at == head)
        {
            return Ok(Arc::clone(log));
        }
        let count = format!("-n{}", COMMITS.saturating_add(1));
        // Invariant: a merge that changed the file is listed against its first parent; by itself
        // git shows none that agrees with either side.
        let args = [
            "--literal-pathspecs",
            "log",
            "--follow",
            "--diff-merges=first-parent",
            "-z",
            "--raw",
            "--numstat",
            "--abbrev=40",
            "--no-color",
            "--no-ext-diff",
            "--format=%x1e%H%x1f%P%x1f%ct%x1f%an%x1f%s",
            &count,
            "--",
            name,
        ];
        let label = "git log --follow";
        let log =
            crate::lane::capture_named(&self.top, label, "git", &args, LOG_WAIT, LOG_CAP, None)?;
        let log = Arc::new(log);
        if let Ok(head) = head {
            let mut logs = lock();
            let logs = logs.get_or_insert_default();
            if logs.len() >= LOGS {
                logs.clear();
            }
            logs.insert(key, (head, Arc::clone(&log)));
        }
        Ok(log)
    }

    fn commits_of(&self, name: &str, notes: &mut Vec<String>) -> Vec<Change> {
        let out = match self.log(name) {
            Ok(out) => out,
            // A repository with no commit yet has no history to miss.
            Err(why) if why.contains("does not have any commits") => return Vec::new(),
            Err(why) => {
                let why = why.lines().next().unwrap_or_default().to_owned();
                let wait = LOG_WAIT.as_secs();
                notes.push(format!(
                    "[… 0 commits listed: {why} (LOG_WAIT {wait} s); `git log --follow -- {name}` on the host lists them]"
                ));
                return Vec::new();
            }
        };
        let mut commits: Vec<Option<(bool, Change)>> = (out.stdout.split('\x1e').skip(1))
            .map(|record| self.commit(record))
            .collect();
        if commits.len() > COMMITS || out.truncated {
            commits.truncate(COMMITS);
            let kept = commits.len();
            notes.push(format!(
                "[… {kept} commits read, newest first (COMMITS {COMMITS}); `git log --follow -- {name}` on the host has the rest]"
            ));
        }
        let left = |change: &Change| change.now.as_ref().map(|now| now.id.clone());
        let brought = commits.iter().flatten().filter(|(merge, _)| !merge);
        let brought: HashSet<Option<String>> = brought.map(|(_, change)| left(change)).collect();
        // A merge that only brought a listed commit in made no change of its own.
        (commits.into_iter().flatten())
            .filter(|(merge, change)| !merge || !brought.contains(&left(change)))
            .map(|(_, change)| change)
            .collect()
    }

    /// One `git log -z --raw --numstat` record and whether it is a merge; `None` where the
    /// commit left the content alone.
    fn commit(&self, record: &str) -> Option<(bool, Change)> {
        let mut fields = record.split('\0');
        let mut head = fields.next()?.split('\x1f');
        let (sha, parents) = (head.next()?, head.next()?);
        let (at, by, subject) = (head.next()?, head.next()?, head.next()?);
        let raw = fields.next()?.trim_start().strip_prefix(':')?;
        let mut raw = raw.split(' ').skip(2);
        let (was, now, status) = (raw.next()?, raw.next()?, raw.next()?);
        if was == now {
            return None;
        }
        let first = fields.next()?;
        let (old, new) = match status.starts_with(['R', 'C']) {
            true => (first, fields.next()?),
            false => (first, first),
        };
        let mut counts = fields.next()?.split('\t');
        let (added, removed) = (counts.next()?.parse().ok(), counts.next()?.parse().ok());
        let parent = parents.split(' ').next().unwrap_or_default();
        let there = |id: &str| !id.chars().all(|c| c == '0');
        let object = |id: &str| {
            there(id).then(|| Object {
                id: id.to_owned(),
                size: 0,
                folder: false,
                bytes: Vec::new(),
            })
        };
        let row = HistoryRow {
            id: sha.to_owned(),
            kind: HistoryKind::Commit,
            at: at.parse::<u64>().ok()?.saturating_mul(1_000),
            title: subject.to_owned(),
            by: Some(by.to_owned()),
            was: (there(was) && !parent.is_empty()).then(|| address(GIT, parent, old)),
            now: there(now).then(|| address(GIT, sha, new)),
            path: (!self.names.iter().any(|name| name == new)).then(|| new.to_owned()),
            added,
            removed,
            ..HistoryRow::default()
        };
        let change = Change {
            row,
            was: object(was),
            now: object(now),
        };
        Some((parents.contains(' '), change))
    }
}
