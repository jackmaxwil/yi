//! The commits that changed one file, its renames followed.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use yi_tools::{CommandCapture, Object};
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::url::GIT;

use crate::file_cache::Stamp;

use super::{COMMITS, Change, LOG_WAIT, Name, Timeline, address};

/// Git's output for a thousand commits of one path, each a few hundred bytes.
const LOG_CAP: usize = 4 << 20;
/// Files whose log is kept until a commit lands, so each page of one list does not ask again.
const LOGS: usize = 16;

struct Commit {
    change: Change,
    /// The file before and after it, by name.
    names: [String; 2],
    /// A merge's parents. Git gives no ids for a file renamed in one, so its content is asked for.
    merged: Vec<String>,
}

type Logs = HashMap<(PathBuf, String), (Head, Arc<CommandCapture>)>;

/// The commit checked out, and the file that says how much of its history is here.
type Head = (String, Option<Stamp>);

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
        let head = ["rev-parse", "HEAD", "--git-path", "shallow"];
        let head = crate::lane::capture(&self.top, "git", &head, LOG_WAIT).map(|told| {
            let shallow = told.lines().nth(1).map(|at| self.top.join(at));
            let shallow = shallow.and_then(|at| Stamp::of(&at, None));
            (told, shallow)
        });
        let key = (self.top.clone(), name.to_owned());
        if let (Ok(head), Some(logs)) = (&head, lock().as_ref())
            && let Some((_, log)) = logs.get(&key).filter(|(at, _)| at == head)
        {
            return Ok(Arc::clone(log));
        }
        let count = format!("-n{}", COMMITS.saturating_add(1));
        // Invariant: against its first parent a merge reads as the side branch's rename, and
        // `--follow` then loses that branch's later commits; by itself git shows no merge at all.
        let args = [
            "--literal-pathspecs",
            "log",
            "--follow",
            "--diff-merges=dense-combined",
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
        let mut commits: Vec<Option<Commit>> = (out.stdout.split('\x1e').skip(1))
            .map(|record| self.commit(record))
            .collect();
        if commits.len() > COMMITS || out.truncated {
            commits.truncate(COMMITS);
            let kept = commits.len();
            notes.push(format!(
                "[… {kept} commits read, newest first (COMMITS {COMMITS}); `git log --follow -- {name}` on the host has the rest]"
            ));
        }
        let commits: Vec<Commit> = commits.into_iter().flatten().collect();
        let names: BTreeSet<&String> = commits.iter().flat_map(|commit| &commit.names).collect();
        let at = |id: &str, name: &str| format!("{id}:{name}");
        let merges = commits.iter().filter(|commit| !commit.merged.is_empty());
        let asked = merges.flat_map(|merge| {
            let ids = merge.merged.iter().chain([&merge.change.row.id]);
            ids.flat_map(|id| names.iter().map(move |name| at(id, name)))
        });
        let asked: Vec<String> = asked.collect();
        let held = crate::lane::hostgit::objects(&self.top, &asked, false).unwrap_or_else(|why| {
            notes.push(format!(
                "[… no merge listed: {why}; `git log --follow --merges -- {name}` on the host lists them]"
            ));
            HashMap::new()
        });
        let of = |id: &str, name: &str| held.get(&at(id, name)).cloned();
        let whole = |commit: &Commit| {
            let mut change = commit.change.clone();
            let Some(first) = commit.merged.first() else {
                return Some(change);
            };
            let [old, new] = &commit.names;
            (change.was, change.now) = (of(first, old), of(&change.row.id, new));
            change.row.was.take_if(|_| change.was.is_none());
            change.row.now.take_if(|_| change.now.is_none());
            // A merge that only took one side's content made no change of its own.
            let took = |side: &String| {
                let mut theirs = names.iter().filter_map(|name| of(side, name));
                match &change.now {
                    Some(now) => theirs.any(|it| it == *now),
                    None => theirs.next().is_none(),
                }
            };
            (!commit.merged.iter().any(took)).then_some(change)
        };
        commits.iter().filter_map(whole).collect()
    }

    /// One `git log -z --raw --numstat` record; `None` where the commit left the content alone.
    fn commit(&self, record: &str) -> Option<Commit> {
        let mut fields = record.split('\0');
        let mut head = fields.next()?.split('\x1f');
        let (sha, parents) = (head.next()?, head.next()?);
        let (at, by, subject) = (head.next()?, head.next()?, head.next()?);
        let merge = parents.contains(' ');
        let (mut was, mut now) = ("", "");
        if !merge {
            let raw = fields.next()?.trim_start().strip_prefix(':')?;
            let mut raw = raw.split(' ').skip(2);
            let status;
            (was, now, status) = (raw.next()?, raw.next()?, raw.next()?);
            if was == now {
                return None;
            }
            // The names, which the counts have too.
            fields.nth(usize::from(status.starts_with(['R', 'C'])))?;
        }
        let mut counts = fields.find(|field| !field.is_empty())?.split('\t');
        let (added, removed) = (counts.next()?.parse().ok(), counts.next()?.parse().ok());
        let (old, new) = match counts.next()? {
            "" => (fields.next()?, fields.next()?),
            name => (name, name),
        };
        let parent = parents.split(' ').next().unwrap_or_default();
        let there = |id: &str| merge || !id.chars().all(|c| c == '0');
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
        Some(Commit {
            change,
            names: [old, new].map(str::to_owned),
            merged: (parents.split(' ').filter(|_| merge))
                .map(str::to_owned)
                .collect(),
        })
    }
}
