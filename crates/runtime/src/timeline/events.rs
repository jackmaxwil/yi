//! The changes Yi's own records hold: each chat's snapshots, turns, undos and a person's saves,
//! turned into one row a change with each change credited once.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use yi_tools::{Checkpoints, Object, Origin, Renames, TreeId};
use yi_types::checkpoint::{
    CHECKPOINT_ENTRY_TYPE, CheckpointAt, CheckpointData, FILE_SAVED_ENTRY_TYPE, FileSaved,
    TREE_SNAPSHOT_ENTRY_TYPE, TreeSnapshot,
};
use yi_types::entry::Entry;
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::message::{AgentMessage, Content};
use yi_types::wire::{Fact, JsonlV4Header, Mutation};

use super::commits::Moved;
use super::{CHATS, Change, Cut, DAYS, Name, RENAMES, Recorded, Timeline, address, within};
use crate::draft::Saved;
use crate::file_cache::Stamp;
use crate::retention::SNAPSHOTS_KEPT;

/// How far apart two records of one moment may be stamped: a save lands on disk before its
/// record is written, so a snapshot between the two is already past it.
const SLACK: u64 = 2_000;
/// Sessions kept read; past it the memory starts over rather than grow.
const SCANS: usize = 4_096;
const TITLE: usize = 80;
/// Who changed a file when two chats were at work and no step of either names it.
const NOBODY: &str = "A turn in this folder";

/// Records a person's save in the chat it was made through, its content beside the snapshots.
/// A record that cannot be made never fails the save it is of.
pub fn record_save(
    home: &Path,
    root: &Path,
    store: &yi_session::SharedSession,
    path: &str,
    saved: &Saved,
) -> Result<(), String> {
    let (_, path) = crate::draft::placed(root, path)?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let kept = Checkpoints::open(&crate::checkpoint::checkpoint_root(home), &root)
        .map_err(|error| error.to_string())?;
    let path = kept.spelled(&path);
    let keep = |bytes: &[u8]| match kept.keep(&path, bytes) {
        Ok(id) => Ok(id.as_str().to_owned()),
        Err(error) => Err(error.to_string()),
    };
    let record = FileSaved {
        root: root.to_string_lossy().into_owned(),
        was: saved.was.as_deref().map(keep).transpose()?,
        now: keep(&saved.now)?,
        path,
        at: Some(saved.at),
    };
    yi_session::lock_session(store)
        .append_custom_record(&record)
        .map(|_id| ())
        .map_err(|error| error.to_string())
}

/// Saves recorded at once: each is some eight short runs of git, mostly waiting.
// ponytail: 20 to 40 ms a file, which the next timeline waits for; one `git fast-import` if felt.
const RECORDERS: usize = 8;

/// [`record_save`] for every file one replace wrote.
pub fn record_saves(
    home: &Path,
    root: &Path,
    store: &yi_session::SharedSession,
    saves: &[(String, Saved)],
) {
    std::thread::scope(|scope| {
        for share in saves.chunks(saves.len().div_ceil(RECORDERS).max(1)) {
            scope.spawn(move || {
                for (path, saved) in share {
                    // The file is written by now, so a record that fails is only not listed.
                    let _unlisted = record_save(home, root, store, path, saved);
                }
            });
        }
    });
}

enum Mark {
    Turn(CheckpointData),
    Step(TreeSnapshot),
    Saved(FileSaved),
}

impl Mark {
    fn is(&self, at: &CheckpointAt) -> bool {
        matches!(self, Self::Turn(data) if data.at == *at)
    }

    fn root(&self) -> Option<&str> {
        match self {
            Self::Turn(data) => data.root.as_deref(),
            Self::Step(step) => step.root.as_deref(),
            Self::Saved(saved) => Some(&saved.root),
        }
    }
}

struct Point {
    entry: String,
    at: u64,
    turn: Option<String>,
    mark: Mark,
    /// What a step was asked to do, where its snapshot is its own.
    call: Option<Call>,
}

struct Call {
    title: String,
    targets: Vec<PathBuf>,
}

/// What one session file says about its project's files, whichever file is asked about.
struct Scan {
    id: String,
    name: Option<String>,
    cwd: String,
    points: Vec<Point>,
}

type Scans = HashMap<PathBuf, (Stamp, Arc<Scan>)>;

fn scanned(file: &Path) -> Option<Arc<Scan>> {
    static HELD: Mutex<Option<Scans>> = Mutex::new(None);
    let stamp = Stamp::of(file, None)?;
    let held = |held: &Scans| {
        let (seen, scan) = held.get(file)?;
        (*seen == stamp).then(|| Arc::clone(scan))
    };
    let lock = || HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(scan) = lock().as_ref().and_then(held) {
        return Some(scan);
    }
    let bytes = std::fs::read(file).ok()?;
    let scan = Arc::new(scan(&String::from_utf8_lossy(&bytes))?);
    let mut scans = lock();
    let scans = scans.get_or_insert_default();
    if scans.len() >= SCANS {
        scans.clear();
    }
    scans.insert(file.to_path_buf(), (stamp, Arc::clone(&scan)));
    Some(scan)
}

fn scan(text: &str) -> Option<Scan> {
    let lines: Vec<&str> = text.lines().collect();
    let header: JsonlV4Header = serde_json::from_str(lines.first()?).ok()?;
    let (mut points, mut turn, mut said) = (Vec::new(), None::<String>, None);
    let (mut named, mut first) = (None, None);
    let mut open = false;
    let ours = [
        CHECKPOINT_ENTRY_TYPE,
        TREE_SNAPSHOT_ENTRY_TYPE,
        FILE_SAVED_ENTRY_TYPE,
    ];
    let ours = ours.map(|name| format!(r#""customType":"{name}""#));
    for (at, line) in lines.iter().enumerate().skip(1) {
        // Invariant: only the lines that can matter are parsed; a session holds megabytes of others.
        let told = [r#""role":"user""#, r#""fact":"name""#];
        let told = told.iter().any(|told| line.contains(told));
        if !told && !ours.iter().any(|name| line.contains(name)) {
            continue;
        }
        let entry = match serde_json::from_str::<Mutation>(line) {
            Ok(Mutation::Entry { entry, .. }) => entry,
            Ok(Mutation::Fact {
                fact: Fact::Name { name },
                ..
            }) => {
                named = name;
                continue;
            }
            _ => continue,
        };
        let (entry, stamp, mark) = match entry {
            Entry::Message {
                message: AgentMessage::User { content, .. },
                ..
            } => {
                let words = yi_session::session_title(&crate::rewind::user_text(&content));
                first = first.or_else(|| words.clone());
                if open && turn.is_none() {
                    turn = words;
                } else {
                    said = words;
                }
                continue;
            }
            Entry::Custom {
                id,
                custom_type,
                data: Some(data),
                timestamp,
                ..
            } => match mark(&custom_type, data) {
                Some(mark) => (id, timestamp, mark),
                None => continue,
            },
            _ => continue,
        };
        // The prompt is recorded beside the turn's first snapshot, on either side of it.
        if mark.is(&CheckpointAt::TurnStart) {
            (turn, open) = (said.take(), true);
        }
        let ends = mark.is(&CheckpointAt::TurnEnd);
        let call = match &mark {
            Mark::Step(TreeSnapshot { call: Some(id), .. }) => {
                let cwd = Path::new(mark.root().unwrap_or(&header.cwd));
                call(lines.get(..at).unwrap_or_default(), id, cwd)
            }
            _ => None,
        };
        points.push(Point {
            entry,
            at: stamp,
            turn: turn.clone(),
            mark,
            call,
        });
        if ends {
            (turn, said, open) = (None, None, false);
        }
    }
    Some(Scan {
        id: header.id,
        name: named.or(first),
        cwd: header.cwd,
        points,
    })
}

/// The call a snapshot was taken after: the nearest one before it with that id, since a provider
/// may count its ids from the start again each turn.
fn call(before: &[&str], id: &str, cwd: &Path) -> Option<Call> {
    let holds = |line: &&&str| line.contains(r#""type":"toolCall""#) && line.contains(id);
    before.iter().rev().filter(holds).find_map(|line| {
        let Ok(Mutation::Entry {
            entry:
                Entry::Message {
                    message: AgentMessage::Assistant { content, .. },
                    ..
                },
            ..
        }) = serde_json::from_str::<Mutation>(line)
        else {
            return None;
        };
        content.into_iter().find_map(|block| match block {
            Content::ToolCall {
                id: own,
                name,
                arguments,
                ..
            } if own == id => Some(Call {
                title: title(&name, &arguments, cwd),
                targets: crate::permission::extract_targets(&name, &arguments, cwd),
            }),
            _ => None,
        })
    })
}

fn mark(name: &str, data: Value) -> Option<Mark> {
    match name {
        TREE_SNAPSHOT_ENTRY_TYPE => serde_json::from_value(data).ok().map(Mark::Step),
        FILE_SAVED_ENTRY_TYPE => serde_json::from_value(data).ok().map(Mark::Saved),
        _ => serde_json::from_value(data).ok().map(Mark::Turn),
    }
}

/// One recorded change of the project, before this file is looked for in it: the tree before,
/// none where a save made the file, and the tree after.
#[derive(Clone)]
struct Event<'a> {
    point: &'a Point,
    /// The chat it was made in, a subagent's work being its chat's.
    chat: &'a Scan,
    since: u64,
    was: Option<&'a str>,
    now: &'a str,
    folder: Folder,
}

/// Where a record's trees were taken: the repository top (or project) they are of, and the
/// folder of it they hold.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Folder {
    top: PathBuf,
    offset: PathBuf,
}

/// A turn of one chat, which runs on where no end of it is recorded.
struct Open<'a> {
    chat: &'a str,
    top: PathBuf,
    from: u64,
    to: u64,
}

/// How surely a record names who made the change: a save names itself, a step that names the
/// file more than one that names none, and a whole turn least.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sure {
    Turn,
    Step,
    Named,
    Person,
}

/// The file in one tree: what it holds, its name there, and the address that reads it.
#[derive(Clone)]
struct Version {
    object: Object,
    name: String,
    address: String,
}

/// A changed file, one event's worth, or the part of it no surer record has.
#[derive(Clone)]
struct Found<'a> {
    event: Event<'a>,
    was: Option<Version>,
    now: Option<Version>,
    at: u64,
    /// Which part, where the change is split by others made inside it.
    part: Option<usize>,
    sure: Sure,
    shared: bool,
}

struct Gone;

/// One look at a folder's files, the whole folder's or the one a save wrote.
struct Seen<'a> {
    tree: &'a str,
    at: u64,
    whole: bool,
}

/// A folder's looks, oldest first, and the names the file had there, followed back through them.
struct Trail<'a> {
    seen: Vec<Seen<'a>>,
    names: Vec<Name>,
    /// Git's renames that `names` has.
    used: usize,
    done: bool,
    unsure: bool,
}

type Trails<'a> = HashMap<Folder, Trail<'a>>;

impl Trail<'_> {
    /// The name before the last one and until when it was: git's rename where it has one, else
    /// what two looks beside each other show. Empty where the file before was another.
    fn before(
        &mut self,
        folder: &Folder,
        held: &Held,
        moves: &[Moved],
        here: bool,
        renames: impl Fn(&str, &str) -> Option<Renames>,
    ) -> Option<Name> {
        let until = self.names.last()?.1;
        let last = self.names.iter().filter(|(_, till)| *till == until);
        let last: Vec<&String> = last.map(|(name, _)| name).collect();
        let look = |seen: &Seen, name: &str| {
            let object = held.get(&format!("{}:{}", seen.tree, within(&folder.offset, name)?))?;
            (!object.folder).then_some(&*object.id)
        };
        let has = |seen: &Seen, name: &str| look(seen, name).is_some();
        let is = |seen: &&Seen| last.iter().any(|name| has(seen, name));
        let seen: Vec<&Seen> = self.seen.iter().filter(|seen| seen.at < until).collect();
        let mut next = moves.iter().enumerate().skip(self.used);
        if let Some((at, moved)) = next.find(|(_, moved)| last.contains(&&moved.to)) {
            self.used = at.saturating_add(1);
            // The last look at the file before it, under the newest name any look has: a name two
            // files held in turn is this one's only after it.
            let mut from = &moved.to;
            let old = moves.iter().skip(at).find_map(|older| {
                if older.to != *from {
                    return None;
                }
                from = &older.from;
                let name = if from.is_empty() { &older.to } else { from };
                // Git stamps a commit to the second, so a look in that second came before it only
                // where it has what the commit renamed, or the one name and not the other.
                let second = older.at.saturating_add(999);
                seen.iter().rposition(|seen| match look(seen, name) {
                    Some(id) if older.held.iter().any(|held| held == id) => seen.at <= second,
                    Some(_) if seen.whole && !is(seen) => seen.at <= second,
                    Some(_) => seen.at <= older.at,
                    None => false,
                })
            });
            let least = old.and_then(|old| seen.get(old)).map_or(0, |seen| seen.at);
            let mut after = seen.iter().filter(|seen| seen.at > least);
            let till = if moved.from.is_empty() {
                let gone = after.find(|seen| seen.whole && !is(seen));
                let second = moved.at.saturating_add(999);
                gone.map_or(second, |gone| gone.at.min(second))
            } else {
                let new = after.find(|seen| is(seen));
                new.map_or(moved.at, |new| new.at.min(moved.at))
            };
            let till = till.max(least.saturating_add(1));
            return Some((moved.from.clone(), till.min(until.saturating_sub(1))));
        }
        let whole: Vec<&Seen> = seen.iter().copied().filter(|seen| seen.whole).collect();
        let mut made = (here || until != u64::MAX) && whole.last().is_some_and(|seen| !is(seen));
        for pair in whole.windows(2).rev() {
            let [was, now] = pair else { continue };
            let changed = || renames(was.tree, now.tree);
            if !is(was) && is(now) {
                made = true;
                let name = last.iter().find(|name| has(now, name))?;
                let origin =
                    within(&folder.offset, name).and_then(|at| Some(changed()?.origin(&at)));
                self.unsure = origin == Some(Origin::Unsure);
                if let Some(Origin::Renamed(from, _)) = origin {
                    let from = folder.offset.join(from).to_string_lossy().into_owned();
                    let new = seen.iter().find(|seen| seen.at > was.at && is(seen));
                    return Some((from, new.map_or(now.at, |new| new.at)));
                }
            } else if made && is(was) && !is(now) {
                let went = last.iter().filter_map(|name| within(&folder.offset, name));
                let went: Vec<String> = went.collect();
                if changed().is_some_and(|told| went.iter().any(|name| told.left(name).is_some())) {
                    return Some((String::new(), now.at));
                }
            }
        }
        None
    }
}

impl Timeline {
    fn folder(&self, root: &str) -> Option<Folder> {
        let root = Path::new(root);
        let real = root.canonicalize();
        let there = real.is_ok();
        let root = real.unwrap_or_else(|_| root.to_path_buf());
        if !self.in_git {
            return (root == self.root).then(|| Folder {
                top: self.top.clone(),
                offset: PathBuf::new(),
            });
        }
        // A checkout that is gone was a repository's top: only chats' own copies are removed.
        let top = if there {
            yi_tools::git_root(&root)?
        } else if root.starts_with(&self.top) {
            self.top.clone()
        } else {
            root.clone()
        };
        let offset = root.strip_prefix(&top).ok()?.to_path_buf();
        Some(Folder { top, offset })
    }

    /// Every change Yi recorded to this file, and the names it went by, newest first.
    pub(super) fn recorded(&self) -> Result<Recorded, String> {
        let store = self.store()?;
        let (mut cuts, mut old) = (Vec::new(), false);
        let logs = self.logs(&mut cuts, &mut old);
        let (events, turns, mut trails) = self.events(&logs);
        let moves = &self.told().moves;
        let own = self.names.len();
        let most = own.saturating_add(RENAMES);
        let here = self.file.exists();
        let renames = |was: &str, now: &str| store.renames(&TreeId::new(was), &TreeId::new(now));
        let held = loop {
            let held = store
                .objects(&asked(&events, &trails, moves), false)
                .map_err(|error| error.to_string())?;
            let mut more = false;
            for (folder, trail) in &mut trails {
                if trail.done || trail.names.len() > most {
                    continue;
                }
                let before = trail.before(folder, &held, moves, here, renames);
                trail.done = before.as_ref().is_none_or(|(name, _)| name.is_empty());
                more |= !trail.done;
                trail.names.extend(before);
            }
            if !more {
                break held;
            }
        };
        let mut found = self.found(events, &held, &trails, &mut old);
        // One more than the bound is looked for, which is how it is known to have cut, and what
        // came before that rename goes with it: it would read as the file being made then.
        for (folder, trail) in &mut trails {
            let Some((name, renamed)) = trail.names.get(most).cloned() else {
                continue;
            };
            trail.names.truncate(most);
            if name.is_empty() || trail.seen.first().is_none_or(|seen| seen.at >= renamed) {
                continue;
            }
            found.retain(|change| change.event.folder != *folder || change.at >= renamed);
            if cuts.iter().any(|cut| cut.limit.starts_with("RENAMES")) {
                continue;
            }
            let name = self.names.first().map_or("", String::as_str);
            cuts.push(Cut {
                limit: format!("RENAMES {RENAMES}"),
                note: format!(
                    "[… {RENAMES} renames followed back (RENAMES {RENAMES}); older changes are not listed; `git log --follow -- {name}` has the committed ones]"
                ),
            });
        }
        if old {
            cuts.push(Cut {
                limit: format!("SNAPSHOTS_KEPT {DAYS} days"),
                note: format!(
                    "[… what Yi changed more than {DAYS} days ago is listed as commits only: the content of older snapshots and saves is gone (SNAPSHOTS_KEPT); `git log --follow` on the host goes back further]"
                ),
            });
        }
        let found = credited(found).into_iter().rev();
        let changes = found.map(|one| self.change(one, &turns)).collect();
        let ours = trails.into_iter().filter(|(at, _)| at.top == self.top);
        let ours = ours.max_by_key(|(_, trail)| trail.names.len());
        Ok(Recorded {
            changes,
            unsure: ours.as_ref().is_some_and(|(_, trail)| trail.unsure),
            names: ours.map_or_else(|| self.now(), |(_, trail)| trail.names),
            cuts,
        })
    }

    fn now(&self) -> Vec<Name> {
        let names = self.names.iter();
        names.map(|name| (name.clone(), u64::MAX)).collect()
    }

    /// The session files young enough to have content left, each chat's and its subagents', as
    /// their chat and themselves. Invariant: oldest first, so a fork's copies come after.
    fn logs(&self, cuts: &mut Vec<Cut>, old: &mut bool) -> Vec<(Arc<Scan>, Arc<Scan>)> {
        let mut young: Vec<(std::time::SystemTime, PathBuf, PathBuf)> = Vec::new();
        for chat in crate::history::repo_sessions(&self.sessions, &self.root).files {
            let mut files = vec![chat.clone()];
            let mut dirs = vec![chat.with_extension("")];
            while let Some(dir) = dirs.pop() {
                let below = std::fs::read_dir(dir.join("children"));
                for child in below.into_iter().flatten().flatten() {
                    let child = child.path();
                    files.extend(crate::history::jsonl_files(&child));
                    dirs.push(child);
                }
            }
            for file in files {
                let Ok(at) = std::fs::metadata(&file).and_then(|meta| meta.modified()) else {
                    continue;
                };
                match at.elapsed() {
                    Ok(age) if age > SNAPSHOTS_KEPT => *old = true,
                    _ => young.push((at, chat.clone(), file)),
                }
            }
        }
        young.sort_by(|a, b| b.cmp(a));
        let total = young.len();
        if total > CHATS {
            young.truncate(CHATS);
            cuts.push(Cut {
                limit: format!("CHATS {CHATS}"),
                note: format!(
                    "[… {CHATS} of {total} chats read, each subagent's counted, newest first (CHATS {CHATS}); what an older one changed shows only as a commit]"
                ),
            });
        }
        young.sort_by(|(_, _, a), (_, _, b)| a.file_name().cmp(&b.file_name()));
        (young.into_iter())
            .filter_map(|(_, chat, file)| Some((scanned(&chat)?, scanned(&file)?)))
            .collect()
    }

    fn events<'a>(&self, logs: &'a [(Arc<Scan>, Arc<Scan>)]) -> Events<'a> {
        let mut trails: Trails<'a> = HashMap::new();
        let mut turns: Vec<Open<'a>> = Vec::new();
        let mut folders: HashMap<&str, Option<Folder>> = HashMap::new();
        let mut told = HashSet::new();
        let mut events = Vec::new();
        for (chat, scan) in logs {
            let mut last: Option<(&str, u64, Folder)> = None;
            let mut open: Option<usize> = None;
            for point in &scan.points {
                let root = point.mark.root().unwrap_or(&scan.cwd);
                let folder = folders.entry(root).or_insert_with(|| self.folder(root));
                let Some(folder) = folder.clone() else {
                    continue;
                };
                // Invariant: a fork copies its parent's records as they are, and the parent, the
                // older of the two, keeps them.
                let own = told.insert((point.entry.as_str(), point.at));
                let starts = point.mark.is(&CheckpointAt::TurnStart);
                if starts || point.mark.is(&CheckpointAt::TurnEnd) {
                    if let Some(turn) = open.take().and_then(|open| turns.get_mut(open)) {
                        turn.to = point.at;
                    }
                    open = (starts && own).then_some(turns.len());
                    turns.extend(open.map(|_| Open {
                        chat: &chat.id,
                        top: folder.top.clone(),
                        from: point.at,
                        to: u64::MAX,
                    }));
                }
                let saw: &[(&str, u64)] = match &point.mark {
                    _ if !own => &[],
                    Mark::Saved(saved) => &[(&saved.now, point.at)],
                    Mark::Turn(CheckpointData {
                        tree,
                        after: Some(after),
                        ..
                    }) => &[(tree, point.at.saturating_sub(1)), (after, point.at)],
                    Mark::Turn(CheckpointData { tree, .. })
                    | Mark::Step(TreeSnapshot { tree, .. }) => &[(tree, point.at)],
                };
                let trail = trails.entry(folder.clone()).or_insert_with(|| Trail {
                    seen: Vec::new(),
                    names: self.now(),
                    used: 0,
                    done: false,
                    unsure: false,
                });
                trail.seen.extend(saw.iter().map(|(tree, at)| Seen {
                    tree,
                    at: *at,
                    whole: !matches!(point.mark, Mark::Saved(_)),
                }));
                let (was, now, since) = match &point.mark {
                    Mark::Saved(saved) => (saved.was.as_deref(), &saved.now, point.at),
                    Mark::Turn(data) if data.at == CheckpointAt::Undo => {
                        let Some(after) = &data.after else { continue };
                        last = Some((after, point.at, folder.clone()));
                        (Some(&*data.tree), after, point.at.saturating_sub(1))
                    }
                    Mark::Turn(CheckpointData { tree, .. })
                    | Mark::Step(TreeSnapshot { tree, .. }) => {
                        let before = last.replace((tree, point.at, folder.clone()));
                        let before = before.filter(|(was, _, held)| *held == folder && was != tree);
                        let starts = point.mark.is(&CheckpointAt::TurnStart);
                        let Some((was, since, _)) = before.filter(|_| !starts) else {
                            continue;
                        };
                        (Some(was), tree, since)
                    }
                };
                if own {
                    events.push(Event {
                        point,
                        chat,
                        since,
                        was,
                        now,
                        folder,
                    });
                }
            }
        }
        for trail in trails.values_mut() {
            trail.seen.sort_by_key(|seen| seen.at);
        }
        (events, turns, trails)
    }

    /// The events that changed this file's content, each with how surely it says who did.
    fn found<'a>(
        &self,
        events: Vec<Event<'a>>,
        held: &Held,
        trails: &Trails<'_>,
        old: &mut bool,
    ) -> Vec<Found<'a>> {
        let mut found = Vec::new();
        for event in events {
            let names = trails.get(&event.folder).map(|trail| &*trail.names);
            let (Ok(was), Ok(now)) = event.sides(held, names.unwrap_or_default()) else {
                *old = true;
                continue;
            };
            let Some(name) = now.as_ref().or(was.as_ref()).map(|side| &side.name) else {
                continue;
            };
            if id(&was) == id(&now) {
                continue;
            }
            let this = event.folder.top.join(name);
            found.push(Found {
                at: event.point.at,
                sure: sure(event.point, &this),
                part: None,
                shared: false,
                event,
                was,
                now,
            });
        }
        // Two saves may be recorded the other way round from how the file took them, so they
        // share out the times of their records in the order each says it was written.
        let mut saves: Vec<_> = (found.iter_mut())
            .filter_map(|one| match &one.event.point.mark {
                Mark::Saved(saved) => Some((saved.at.unwrap_or(one.at), &mut one.at)),
                _ => None,
            })
            .collect();
        let mut times: Vec<u64> = saves.iter().map(|(_, at)| **at).collect();
        times.sort_unstable();
        saves.sort_by_key(|(written, _)| *written);
        for ((_, at), time) in saves.into_iter().zip(times) {
            *at = time;
        }
        found
    }

    fn change(&self, found: Found<'_>, turns: &[Open<'_>]) -> Change {
        let (point, chat) = (found.event.point, found.event.chat);
        let beside = |turn: &Open| {
            turn.chat != chat.id
                && turn.top == found.event.folder.top
                && turn.from < found.at
                && turn.to > found.event.since
        };
        let doubt = found.sure == Sure::Step && turns.iter().any(beside);
        let turn = point.turn.clone();
        let a_turn = || turn.clone().unwrap_or_else(|| "a turn".to_owned());
        let (kind, title, note) = match &point.mark {
            _ if found.shared => (
                HistoryKind::Turn,
                NOBODY.to_owned(),
                Some(SHARED.to_owned()),
            ),
            Mark::Saved(_) => (HistoryKind::Save, "Saved in an editor".to_owned(), None),
            Mark::Turn(data) if data.at == CheckpointAt::Undo => {
                (HistoryKind::Undo, "Put back by undo".to_owned(), None)
            }
            Mark::Turn(data) => (HistoryKind::Turn, a_turn(), data.steps_off.map(steps_row)),
            Mark::Step(step) => match &point.call {
                Some(call) if found.sure > Sure::Turn => {
                    let note = doubt.then(|| BESIDE.to_owned());
                    (HistoryKind::Step, call.title.clone(), note)
                }
                Some(call) => (HistoryKind::Turn, a_turn(), Some(unnamed_row(&call.title))),
                None => (
                    HistoryKind::Turn,
                    a_turn(),
                    step.call.is_none().then(|| TOGETHER.to_owned()),
                ),
            },
        };
        let part = found.part.map(|part| format!("~{part}"));
        let address = |side: &Option<Version>| Some(side.as_ref()?.address.clone());
        let side = found.now.as_ref().or(found.was.as_ref());
        let name = side.map(|side| &side.name);
        let row = HistoryRow {
            id: format!("{}:{}{}", chat.id, point.entry, part.unwrap_or_default()),
            at: found.at,
            was: address(&found.was),
            now: address(&found.now),
            path: name.filter(|name| !self.names.contains(name)).cloned(),
            chat: chat.name.clone().filter(|_| !found.shared),
            turn: turn.filter(|turn| *turn != title && !found.shared),
            elsewhere: found.event.folder.top != self.top,
            session: (!found.shared).then(|| chat.id.clone()),
            kind,
            title,
            note,
            ..HistoryRow::default()
        };
        Change {
            row,
            was: found.was.map(|side| side.object),
            now: found.now.map(|side| side.object),
        }
    }
}

/// Whether a record names who changed the file `this`. A step whose tool names its files, none
/// of them this one, did not: only its turn is known.
fn sure(point: &Point, this: &Path) -> Sure {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if matches!(point.mark, Mark::Saved(_)) || point.mark.is(&CheckpointAt::Undo) {
        return Sure::Person;
    }
    let Some(call) = &point.call else {
        return Sure::Turn;
    };
    let (this, targets) = (real(this), call.targets.iter().map(|target| real(target)));
    let targets: Vec<PathBuf> = targets.collect();
    if targets.contains(&this) {
        Sure::Named
    } else if targets.is_empty() || targets.iter().any(|target| this.starts_with(target)) {
        Sure::Step
    } else {
        Sure::Turn
    }
}

/// Steps that ran while one snapshot was taken share the next one, which can name none of them.
const TOGETHER: &str = "[… several steps ran together and share this row, so it names their turn (one snapshot at a time)]";

fn unnamed_row(step: &str) -> String {
    format!(
        "[… 0 steps of this turn name this file: it changed while `{step}` ran, by a command left running or an edit from outside Yi]"
    )
}

const BESIDE: &str = "[… 1 of 2 chats named: another chat's turn was open here while this command ran, and a command does not say which files it changed]";

const SHARED: &str = "[… 0 of 2 chats named: both were at work here when this file changed, and no step of either names it]";

fn steps_row(took: u64) -> String {
    let budget = crate::checkpoint::SNAPSHOT_BUDGET.as_millis();
    format!(
        "[… the last steps of this turn are not told apart: one snapshot of the project took {took} ms, past {budget} ms (snapshot.budget_ms), so they share this row]"
    )
}

fn id(side: &Option<Version>) -> Option<&str> {
    side.as_ref().map(|side| side.object.id.as_str())
}

/// Every name git is asked for: each tree, and this file under each of its names in it.
fn asked(events: &[Event<'_>], trails: &Trails<'_>, moves: &[Moved]) -> Vec<String> {
    let mut asked = HashSet::new();
    for (folder, trail) in trails {
        let names = trail.names.iter().map(|(name, _)| name);
        let names = names.chain(moves.iter().map(|moved| &moved.from));
        let names = names.filter(|name| !name.is_empty());
        let names: BTreeSet<String> = names.filter_map(|at| within(&folder.offset, at)).collect();
        let events = events.iter().filter(|event| event.folder == *folder);
        let trees = events.flat_map(|event| event.was.into_iter().chain([event.now]));
        for tree in trees.chain(trail.seen.iter().map(|seen| seen.tree)) {
            asked.extend(names.iter().map(|at| format!("{tree}:{at}")));
            asked.insert(tree.to_owned());
        }
    }
    asked.into_iter().collect()
}

type Held = HashMap<String, Object>;
type Events<'a> = (Vec<Event<'a>>, Vec<Open<'a>>, Trails<'a>);
type Side = Result<Option<Version>, Gone>;

impl Event<'_> {
    fn sides(&self, held: &Held, names: &[Name]) -> (Side, Side) {
        let side = |tree, then| state(held, tree, then, &self.folder, names);
        (
            side(self.was, self.since),
            side(Some(self.now), self.point.at),
        )
    }
}

/// The file in `tree` under the name it had `then`.
fn state(held: &Held, tree: Option<&str>, then: u64, folder: &Folder, names: &[Name]) -> Side {
    let Some(tree) = tree else {
        return Ok(None);
    };
    if !held.contains_key(tree) {
        return Err(Gone);
    }
    let here = |(name, _): &Name| {
        let at = within(&folder.offset, name)?;
        let object = held.get(&format!("{tree}:{at}"))?;
        (!object.folder).then(|| Version {
            object: object.clone(),
            name: name.clone(),
            address: address("checkpoint", tree, &at),
        })
    };
    let then = names.iter().filter(|(_, until)| *until > then);
    let until = then.clone().map(|(_, until)| *until).min();
    let mut then = then.filter(|(name, till)| Some(*till) == until && !name.is_empty());
    Ok(then.find_map(here))
}

/// Each change credited once, surest record first: two chats in one folder each saw the other's
/// edits, and a save during a turn read as its own. A person's record is exact and kept whole.
fn credited(mut found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    found.sort_by_key(|found| {
        (
            Reverse(found.sure),
            found.at.saturating_sub(found.event.since),
        )
    });
    let mut kept: Vec<Found<'_>> = Vec::new();
    for one in found {
        let left = match one.sure {
            Sure::Person => vec![one],
            _ => left(one, &mut kept),
        };
        kept.extend(left);
    }
    kept
}

/// What is left of a change seen over a stretch of time once the surer ones made in that stretch
/// have theirs, each part standing before the change it came before.
fn left<'a>(one: Found<'a>, kept: &mut [Found<'a>]) -> Vec<Found<'a>> {
    let (since, until) = (one.event.since, one.at);
    let mut inside: Vec<&mut Found<'a>> = (kept.iter_mut())
        .filter(|other| other.event.folder.top == one.event.folder.top)
        .filter(|other| other.event.since < until.saturating_add(SLACK))
        .filter(|other| other.at.saturating_add(SLACK) > since)
        .collect();
    inside.sort_by_key(|other| other.at);
    // One stamped just outside the stretch is part of it only where the two contents meet.
    let (was, now) = (id(&one.was), id(&one.now));
    let ends = inside.partition_point(|other| other.at <= until);
    let after = inside.get(ends..).unwrap_or_default();
    let later = after.first().is_some_and(|other| id(&other.was) == now);
    let late = after.iter().position(|it| !later && id(&it.now) == now);
    inside.truncate(late.map_or(ends, |late| ends.saturating_add(late).saturating_add(1)));
    let starts = inside.partition_point(|other| other.at <= since);
    let before = inside.get(..starts).unwrap_or_default();
    let sooner = before.last().is_some_and(|other| id(&other.now) == was);
    let early = before.iter().position(|it| !sooner && id(&it.was) == was);
    let early = early.unwrap_or(starts);
    let mut parts: Vec<Found<'a>> = Vec::new();
    let mut part = |was: &Option<Version>, now: &Option<Version>, before: Option<u64>| {
        if id(was) != id(now) {
            parts.push(Found {
                was: was.clone(),
                now: now.clone(),
                at: before.map_or(until, |at| at.saturating_sub(1).min(until)),
                part: before.map(|_| parts.len()),
                ..one.clone()
            });
        }
    };
    let mut on = one.was.clone();
    for other in inside.into_iter().skip(early) {
        // The stretch began with it already made.
        if id(&other.now) == id(&on) && other.event.since <= since.saturating_add(SLACK) {
            continue;
        }
        if other.event.since >= since {
            part(&on, &other.was, Some(other.at));
        }
        let as_sure = other.sure == one.sure && one.sure < Sure::Named;
        other.shared |= as_sure && other.event.chat.id != one.event.chat.id;
        on.clone_from(&other.now);
    }
    part(&on, &one.now, None);
    parts
}

/// One step as a row names it: a command as it was typed, another tool by what it was given.
fn title(name: &str, args: &serde_json::Map<String, Value>, cwd: &Path) -> String {
    let short = |text: &str| -> String {
        let line = text.lines().map(str::trim).find(|line| !line.is_empty());
        let line = line.unwrap_or_default();
        match line.chars().count() > TITLE {
            true => line.chars().take(TITLE).chain(['…']).collect(),
            false => line.to_owned(),
        }
    };
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        return format!("$ {}", short(command));
    }
    let files = crate::permission::extract_targets(name, args, cwd);
    let shown = |file: &PathBuf| {
        let file = file.strip_prefix(cwd).unwrap_or(file);
        file.to_string_lossy().into_owned()
    };
    let given = match files.as_slice() {
        [] => args.values().find_map(Value::as_str).map(short),
        [file] => Some(shown(file)),
        [file, rest @ ..] => Some(format!("{} and {} more", shown(file), rest.len())),
    };
    match given.filter(|given| !given.is_empty()) {
        Some(given) => format!("{name} {given}"),
        None => name.to_owned(),
    }
}
