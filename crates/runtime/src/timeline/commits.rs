//! The commits that changed one file, its renames followed.

use yi_tools::Object;
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::url::GIT;

use super::{Change, LOG_WAIT, Timeline, address};

/// Git's output for a thousand commits of one path, each a few hundred bytes.
const LOG_CAP: usize = 4 << 20;

impl Timeline {
    /// The commits of the newest of `names` git has any of.
    pub(super) fn commits(&self, names: &[String], notes: &mut Vec<String>) -> Vec<Change> {
        for name in names {
            let found = self.commits_of(name, notes);
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    fn commits_of(&self, name: &str, notes: &mut Vec<String>) -> Vec<Change> {
        let cap = self.limits.commits;
        let count = format!("-n{}", cap.saturating_add(1));
        let args = [
            "--literal-pathspecs",
            "log",
            "--follow",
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
        let read =
            crate::lane::capture_named(&self.top, label, "git", &args, LOG_WAIT, LOG_CAP, None);
        let out = match read {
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
        let mut commits: Vec<Option<Change>> = (out.stdout.split('\x1e').skip(1))
            .map(|record| self.commit(record))
            .collect();
        if commits.len() > cap || out.truncated {
            commits.truncate(cap);
            let kept = commits.len();
            notes.push(format!(
                "[… {kept} commits read, newest first (COMMITS {cap}); `git log --follow -- {name}` on the host has the rest]"
            ));
        }
        commits.into_iter().flatten().collect()
    }

    /// One `git log -z --raw --numstat` record; `None` where the commit left the content alone.
    fn commit(&self, record: &str) -> Option<Change> {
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
            path: (new != self.name).then(|| new.to_owned()),
            added,
            removed,
            ..HistoryRow::default()
        };
        Some(Change {
            row,
            was: object(was),
            now: object(now),
        })
    }
}
