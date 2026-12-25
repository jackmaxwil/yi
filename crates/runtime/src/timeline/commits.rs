//! The commits that changed one file, its renames followed.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use yi_tools::{CommandCapture, Object, Origin, RENAMES_RAW, Renames};
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::url::GIT;

use crate::file_cache::Stamp;

use super::{COMMITS, Change, LOG_WAIT, Name, Timeline, address};

/// Git's output for a thousand commits of one path, each a few hundred bytes.
const LOG_CAP: usize = 4 << 20;
/// Files whose log is kept until a commit lands, so each page of one list does not ask again.
const LOGS: usize = 16;

/// A name the file took at `at`, from the one it had: empty where the file under it before was
/// another, which a rename took away. `at` is [`u64::MAX`] where no commit has the rename yet.
pub(super) struct Moved {
    pub to: String,
    pub from: String,
    pub at: u64,
    /// The ids of what it held just before and just after.
    pub held: [String; 2],
}

/// What git tells of one file, its commits and their renames newest first.
#[derive(Default)]
pub(super) struct Told {
    pub changes: Vec<Change>,
    pub moves: Vec<Moved>,
    pub notes: Vec<String>,
    /// The file was made where others went away, and git cannot say it was one of them.
    pub unsure: bool,
}

struct Commit {
    change: Change,
    /// The file before and after it, by name.
    names: [String; 2],
    parent: String,
    /// A merge's parents. Git gives no ids for a file renamed in one, so its content is asked for.
    merged: Vec<String>,
}

type Logs = HashMap<(PathBuf, String), (Head, Arc<CommandCapture>)>;

/// The commit checked out, and the file that says how much of its history is here.
type Head = (String, Option<Stamp>);

impl Timeline {
    /// The commits of the newest of `names` git has any of, while it was the file's.
    pub(super) fn commits(&self, names: &[Name], notes: &mut Vec<String>) -> Vec<Change> {
        // Before that the path was another file's, which git cuts off itself where it saw it go.
        let seen = |moved: &Moved| moved.from.is_empty();
        let cut = self.told().moves.iter().any(seen);
        let began = names.iter().find(|(name, _)| name.is_empty() && !cut);
        let began = began.map_or(0, |(_, at)| *at);
        for (name, until) in names.iter().filter(|(name, _)| !name.is_empty()) {
            let older;
            let told = if self.names.contains(name) {
                self.told()
            } else {
                older = self.follow(name, false);
                &older
            };
            let its = began..*until;
            let found = (told.changes.iter()).filter(|commit| its.contains(&commit.row.at));
            let found: Vec<Change> = found.cloned().collect();
            if !found.is_empty() || !told.notes.is_empty() {
                notes.extend(told.notes.iter().cloned());
                return found;
            }
        }
        Vec::new()
    }

    /// What git tells of the file under the name it has now, read once.
    pub(super) fn told(&self) -> &Told {
        self.told.get_or_init(|| {
            let mut names = self.names.iter().filter(|_| self.in_git);
            let mut told = names.next().map(|name| self.follow(name, true));
            for name in names {
                told = told.filter(|told| !told.changes.is_empty() || !told.moves.is_empty());
                told = told.or_else(|| Some(self.follow(name, true)));
            }
            told.unwrap_or_default()
        })
    }

    /// What one commit renamed and took away; none where git does not say in time.
    fn renames(&self, was: &str, now: &str) -> Option<Renames> {
        let args = [&["diff-tree"], &RENAMES_RAW[..], &[was, now]].concat();
        let label = "git diff-tree";
        let (wait, cap) = (LOG_WAIT, LOG_CAP);
        crate::lane::capture_named(&self.top, label, "git", &args, wait, cap, None)
            .ok()
            .filter(|told| !told.truncated)
            .map(|told| Renames::from_text(&told.stdout))
    }

    /// Invariant: `--follow` alone goes on into a file this one was copied from, or another with
    /// the same text, so each commit that gave the file its name is asked what it did as a whole.
    fn follow(&self, name: &str, current: bool) -> Told {
        let mut told = Told::default();
        let mut commits = self.read(None, name, &mut told.notes);
        let gone = |commit: &Commit| commit.merged.is_empty() && commit.change.now.is_none();
        let id = |side: &Option<Object>| side.as_ref().map_or_else(String::new, |it| it.id.clone());
        // The end of an earlier file under this name: the commit that renamed it to another.
        let ended = |commit: &Commit| {
            let Commit { change, names, .. } = Some(commit).filter(|commit| gone(commit))?;
            let renames = self.renames(&commit.parent, &change.row.id)?;
            let after = renames.left(&names[0])?.to_owned();
            Some(Moved {
                to: names[0].clone(),
                from: String::new(),
                at: change.row.at,
                held: [id(&change.was), after],
            })
        };
        let mut at = 0_usize;
        if current && commits.first().is_none_or(gone) && self.file.exists() {
            let here = self.store().ok();
            let here = here.and_then(|store| store.renames_here(&self.path));
            match here.map(|here| here.origin(name)) {
                Some(Origin::Renamed(from, _)) => {
                    told.notes.clear();
                    commits = self.read(None, &from, &mut told.notes);
                    told.moves.push(Moved {
                        to: name.to_owned(),
                        from,
                        at: u64::MAX,
                        held: Default::default(),
                    });
                }
                origin => {
                    if let Some(end) = commits.first().and_then(ended) {
                        told.moves.push(end);
                        told.notes.clear();
                        commits.clear();
                    }
                    told.unsure = origin == Some(Origin::Unsure) && commits.is_empty();
                }
            }
        }
        while let Some(commit) = commits.get_mut(at) {
            at = at.saturating_add(1);
            let [old, new] = commit.names.clone();
            let made = commit.merged.is_empty() && commit.change.was.is_none();
            if (old == new && !made) || commit.parent.is_empty() || !commit.merged.is_empty() {
                continue;
            }
            let row = &mut commit.change.row;
            let origin = self.renames(&commit.parent, &row.id);
            let origin = origin.map(|renames| renames.origin(&new));
            let held = [&commit.change.was, &commit.change.now].map(id);
            let from = match origin {
                Some(Origin::Renamed(from, id)) if id == held[0] => from,
                None if !made => old.clone(),
                origin => {
                    told.unsure = origin == Some(Origin::Unsure);
                    (commit.change.was, row.was) = (None, None);
                    if !made {
                        (row.added, row.removed) = (None, None);
                    }
                    let end = commits.get(at).and_then(ended);
                    let cut = !made || end.is_some();
                    told.moves.extend(end);
                    if cut {
                        told.notes.clear();
                        commits.truncate(at);
                    }
                    told.unsure &= commits.len() == at;
                    continue;
                }
            };
            row.was = Some(address(GIT, &commit.parent, &from));
            commit.names[0].clone_from(&from);
            told.moves.push(Moved {
                to: new,
                from: from.clone(),
                at: row.at,
                held,
            });
            if from != old {
                let parent = commit.parent.clone();
                told.notes.clear();
                commits.truncate(at);
                commits.extend(self.read(Some(&parent), &from, &mut told.notes));
            }
        }
        told.changes = self.whole(&commits, name, &mut told.notes);
        told
    }

    fn log(&self, rev: Option<&str>, name: &str) -> Result<Arc<CommandCapture>, String> {
        static HELD: Mutex<Option<Logs>> = Mutex::new(None);
        let lock = || HELD.lock().unwrap_or_else(PoisonError::into_inner);
        let head = ["rev-parse", "HEAD", "--git-path", "shallow"];
        let head = crate::lane::capture(&self.top, "git", &head, LOG_WAIT).map(|told| {
            let shallow = told.lines().nth(1).map(|at| self.top.join(at));
            let shallow = shallow.and_then(|at| Stamp::of(&at, None));
            (told, shallow)
        });
        let key = (
            self.top.clone(),
            format!("{}:{name}", rev.unwrap_or_default()),
        );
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
        ];
        // Invariant: `HEAD` by its name, where nothing is committed yet, is another error.
        let args = [&args[..], rev.as_slice(), &["--", name]].concat();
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

    fn read(&self, rev: Option<&str>, name: &str, notes: &mut Vec<String>) -> Vec<Commit> {
        let out = match self.log(rev, name) {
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
        commits.into_iter().flatten().collect()
    }

    /// The changes `commits` made, each merge read for what it wrote itself.
    fn whole(&self, commits: &[Commit], name: &str, notes: &mut Vec<String>) -> Vec<Change> {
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
            let renamed = status.starts_with(['R', 'C']);
            if was == now && !renamed {
                return None;
            }
            // The names, which the counts have too.
            fields.nth(usize::from(renamed))?;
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
            parent: parent.to_owned(),
            merged: (parents.split(' ').filter(|_| merge))
                .map(str::to_owned)
                .collect(),
        })
    }
}
