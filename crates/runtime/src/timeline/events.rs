//! The changes Yi's own records hold: each chat's snapshots, turns, undos and a person's saves,
//! turned into one row a change with each change credited once.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use yi_tools::{Checkpoints, Object, TreeId};
use yi_types::checkpoint::{
    CHECKPOINT_ENTRY_TYPE, CheckpointAt, CheckpointData, FILE_SAVED_ENTRY_TYPE, FileSaved,
    TREE_SNAPSHOT_ENTRY_TYPE, TreeSnapshot,
};
use yi_types::entry::Entry;
use yi_types::history::{HistoryKind, HistoryRow};
use yi_types::message::{AgentMessage, Content};
use yi_types::wire::{JsonlV4Header, Mutation};

use super::{Change, DAYS, RENAMES, Timeline, address, within};
use crate::file_cache::Stamp;
use crate::retention::SNAPSHOTS_KEPT;

/// How far apart two records of one moment may be stamped: a save lands on disk before its
/// record is written, so a snapshot between the two is already past it.
const SLACK: u64 = 2_000;
/// Sessions kept read; past it the memory starts over rather than grow.
const SCANS: usize = 4_096;
const TITLE: usize = 80;

/// Records a person's save in the chat it was made through, its content beside the snapshots.
/// A record that cannot be made never fails the save it is of.
pub fn record_save(
    home: &Path,
    root: &Path,
    store: &yi_session::SharedSession,
    path: &str,
    was: Option<&[u8]>,
    now: &[u8],
) -> Result<(), String> {
    let (_, path) = crate::draft::placed(root, path)?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let kept = Checkpoints::open(&crate::checkpoint::checkpoint_root(home), &root)
        .map_err(|error| error.to_string())?;
    let keep = |bytes: &[u8]| {
        let id = kept.keep(&path, bytes);
        id.map(|id| id.as_str().to_owned())
            .map_err(|error| error.to_string())
    };
    let saved = FileSaved {
        root: root.to_string_lossy().into_owned(),
        was: was.map(keep).transpose()?,
        now: keep(now)?,
        path: path.clone(),
    };
    yi_session::lock_session(store)
        .append_custom_record(&saved)
        .map(|_id| ())
        .map_err(|error| error.to_string())
}

enum Mark {
    Start(String),
    End {
        tree: String,
        steps_off: Option<u64>,
    },
    Step {
        tree: String,
        call: Option<String>,
    },
    Undo {
        was: String,
        now: String,
    },
    Saved(FileSaved),
}

struct Point {
    entry: String,
    at: u64,
    turn: Option<String>,
    root: Option<String>,
    mark: Mark,
}

/// What one session file says about its project's files, whichever file is asked about.
struct Scan {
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
    let scan = Arc::new(scan(&lossy(file)?)?);
    let mut scans = lock();
    let scans = scans.get_or_insert_default();
    if scans.len() >= SCANS {
        scans.clear();
    }
    scans.insert(file.to_path_buf(), (stamp, Arc::clone(&scan)));
    Some(scan)
}

fn lossy(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn scan(text: &str) -> Option<Scan> {
    let mut lines = text.lines();
    let header: JsonlV4Header = serde_json::from_str(lines.next()?).ok()?;
    let (mut points, mut turn, mut said) = (Vec::new(), None::<String>, None);
    let mut open = false;
    let ours = [
        CHECKPOINT_ENTRY_TYPE,
        TREE_SNAPSHOT_ENTRY_TYPE,
        FILE_SAVED_ENTRY_TYPE,
    ];
    let ours = ours.map(|name| format!(r#""customType":"{name}""#));
    for line in lines {
        // Invariant: only the lines that can matter are parsed; a session holds megabytes of others.
        let user = line.contains(r#""role":"user""#);
        if !user && !ours.iter().any(|name| line.contains(name)) {
            continue;
        }
        let Ok(Mutation::Entry { entry, .. }) = serde_json::from_str::<Mutation>(line) else {
            continue;
        };
        let (entry, at, mark) = match entry {
            Entry::Message {
                message: AgentMessage::User { content, .. },
                ..
            } => {
                let words = yi_session::session_title(&crate::rewind::user_text(&content));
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
        let (root, mark) = mark;
        // The prompt is recorded beside the turn's first snapshot, on either side of it.
        if matches!(mark, Mark::Start(_)) {
            (turn, open) = (said.take(), true);
        }
        let ends = matches!(mark, Mark::End { .. });
        let turn_now = turn.clone();
        points.push(Point {
            entry,
            at,
            turn: turn_now,
            root,
            mark,
        });
        if ends {
            (turn, said, open) = (None, None, false);
        }
    }
    Some(Scan {
        cwd: header.cwd,
        points,
    })
}

fn mark(name: &str, data: Value) -> Option<(Option<String>, Mark)> {
    match name {
        TREE_SNAPSHOT_ENTRY_TYPE => {
            let TreeSnapshot { tree, call, root } = serde_json::from_value(data).ok()?;
            Some((root, Mark::Step { tree, call }))
        }
        FILE_SAVED_ENTRY_TYPE => {
            let saved: FileSaved = serde_json::from_value(data).ok()?;
            Some((Some(saved.root.clone()), Mark::Saved(saved)))
        }
        _ => {
            let data: CheckpointData = serde_json::from_value(data).ok()?;
            let mark = match data.at {
                CheckpointAt::TurnStart => Mark::Start(data.tree),
                CheckpointAt::TurnEnd => Mark::End {
                    tree: data.tree,
                    steps_off: data.steps_off,
                },
                CheckpointAt::Undo => Mark::Undo {
                    was: data.tree,
                    now: data.after?,
                },
                CheckpointAt::Other(_) => return None,
            };
            Some((data.root, mark))
        }
    }
}

enum Side {
    Tree(String),
    /// One file's content kept by itself; `None` is a file that was not there.
    Kept(Option<String>),
}

/// One recorded change of the project, before this file is looked for in it.
struct Event<'a> {
    point: &'a Point,
    file: &'a Path,
    since: u64,
    was: Side,
    now: Side,
    folder: Folder,
}

/// Where a record's trees were taken: the repository top (or project) they are of, and the
/// folder of it they hold.
#[derive(Clone, PartialEq, Eq)]
struct Folder {
    top: PathBuf,
    offset: PathBuf,
}

/// How surely a record names who made the change: a save names itself, a step that names the
/// file more than one that does not, and a whole turn least.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sure {
    Turn,
    Step,
    Named,
    Person,
}

/// A changed file, one event's worth, still open to a surer record taking part of it.
struct Found<'a> {
    event: Event<'a>,
    was: Option<Object>,
    now: Option<Object>,
    name: String,
    call: Option<Call>,
    sure: Sure,
}

/// What a file is in one tree.
enum State {
    /// The tree itself is past its keeping.
    Gone,
    Absent,
    Here(Object, String),
}

struct Call {
    title: String,
    targets: Vec<PathBuf>,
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
    pub(super) fn recorded(
        &self,
        notes: &mut Vec<String>,
    ) -> Result<(Vec<Change>, Vec<String>), String> {
        let store = self.store()?;
        let mut old = false;
        let files = self.chats(notes, &mut old);
        let scans: Vec<(PathBuf, Arc<Scan>)> = files
            .into_iter()
            .filter_map(|file| Some((file.clone(), scanned(&file)?)))
            .collect();
        let events = self.events(&scans);
        let mut names = vec![self.name.clone()];
        let mut tried = HashSet::new();
        let (held, renames) = loop {
            let held = store
                .objects(&asked(&events, &names), false)
                .map_err(|error| error.to_string())?;
            let known = names.len();
            for event in &events {
                if names.len() > RENAMES {
                    break;
                }
                let (Side::Tree(was), Side::Tree(now)) = (&event.was, &event.now) else {
                    continue;
                };
                let (State::Absent, State::Here(_, name)) = (
                    state(&held, was, &event.folder, &names),
                    state(&held, now, &event.folder, &names),
                ) else {
                    continue;
                };
                if !tried.insert((was.clone(), now.clone())) {
                    continue;
                }
                let before = within(&event.folder.offset, &name).and_then(|at| {
                    store.renamed_from(&TreeId::new(was.as_str()), &TreeId::new(now.as_str()), &at)
                });
                let before = before.map(|at| event.folder.offset.join(at));
                let before = before.map(|at| at.to_string_lossy().into_owned());
                names.extend(before.filter(|name| !names.contains(name)));
            }
            if names.len() == known {
                break (held, names);
            }
        };
        let found = self.found(events, &held, &renames, &mut old);
        if old {
            notes.push(format!(
                "[… what Yi changed more than {DAYS} days ago is listed as commits only: the content of older snapshots and saves is gone (SNAPSHOTS_KEPT); `git log --follow` on the host goes back further]"
            ));
        }
        let chats = chat_names(&found);
        let changes = credited(found)
            .into_iter()
            .map(|found| self.change(found, &chats));
        Ok((changes.collect(), renames))
    }

    /// The project's session files young enough to have content left, newest first.
    fn chats(&self, notes: &mut Vec<String>, old: &mut bool) -> Vec<PathBuf> {
        let all = crate::history::repo_sessions(&self.sessions, &self.root).files;
        let mut young: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        for file in all {
            let Ok(at) = std::fs::metadata(&file).and_then(|meta| meta.modified()) else {
                continue;
            };
            match at.elapsed() {
                Ok(age) if age > SNAPSHOTS_KEPT => *old = true,
                _ => young.push((at, file)),
            }
        }
        young.sort_by(|a, b| b.cmp(a));
        let (total, cap) = (young.len(), self.limits.chats);
        if total > cap {
            young.truncate(cap);
            notes.push(format!(
                "[… {cap} of {total} chats read, newest first (CHATS {cap}); what an older one changed shows only as a commit]"
            ));
        }
        young.into_iter().map(|(_, file)| file).collect()
    }

    fn events<'a>(&self, scans: &'a [(PathBuf, Arc<Scan>)]) -> Vec<Event<'a>> {
        let mut folders: HashMap<&str, Option<Folder>> = HashMap::new();
        let mut told = HashSet::new();
        let mut events = Vec::new();
        for (file, scan) in scans {
            let mut last: Option<(&str, u64, Folder)> = None;
            for point in &scan.points {
                let root = point.root.as_deref().unwrap_or(&scan.cwd);
                let folder = folders.entry(root).or_insert_with(|| self.folder(root));
                let Some(folder) = folder.clone() else {
                    continue;
                };
                let before = last.as_ref().filter(|(_, _, held)| *held == folder);
                let (was, now, since) = match &point.mark {
                    Mark::Start(tree) => {
                        last = Some((tree, point.at, folder));
                        continue;
                    }
                    Mark::End { tree, .. } | Mark::Step { tree, .. } => {
                        let before = before.map(|(tree, at, _)| ((*tree).to_owned(), *at));
                        last = Some((tree, point.at, folder.clone()));
                        let Some((was, since)) = before.filter(|(was, _)| was != tree) else {
                            continue;
                        };
                        (Side::Tree(was), Side::Tree(tree.clone()), since)
                    }
                    Mark::Undo { was, now } => {
                        last = Some((now, point.at, folder.clone()));
                        let sides = (Side::Tree(was.clone()), Side::Tree(now.clone()));
                        (sides.0, sides.1, point.at)
                    }
                    Mark::Saved(saved) => (
                        Side::Kept(saved.was.clone()),
                        Side::Kept(Some(saved.now.clone())),
                        point.at,
                    ),
                };
                // A forked chat starts with its parent's records, which are the parent's.
                if let (Side::Tree(was), Side::Tree(now)) = (&was, &now) {
                    let call = match &point.mark {
                        Mark::Step { call, .. } => call.clone(),
                        _ => None,
                    };
                    if !told.insert((was.clone(), now.clone(), call)) {
                        continue;
                    }
                }
                events.push(Event {
                    point,
                    file,
                    since,
                    was,
                    now,
                    folder,
                });
            }
        }
        events
    }

    /// The events that changed this file's content, each with who made it.
    fn found<'a>(
        &self,
        events: Vec<Event<'a>>,
        held: &HashMap<String, Object>,
        names: &[String],
        old: &mut bool,
    ) -> Vec<Found<'a>> {
        let mut found = Vec::new();
        for event in events {
            let (was, now) = match (&event.was, &event.now) {
                (Side::Tree(was), Side::Tree(now)) => (
                    state(held, was, &event.folder, names),
                    state(held, now, &event.folder, names),
                ),
                (Side::Kept(was), Side::Kept(now)) => {
                    let Mark::Saved(saved) = &event.point.mark else {
                        continue;
                    };
                    let name = event.folder.offset.join(&saved.path);
                    let name = name.to_string_lossy().into_owned();
                    if !names.contains(&name) {
                        continue;
                    }
                    let kept = |id: &Option<String>| match id {
                        None => State::Absent,
                        Some(id) => match held.get(id) {
                            None => State::Gone,
                            Some(kept) => State::Here(kept.clone(), name.clone()),
                        },
                    };
                    (kept(was), kept(now))
                }
                _ => continue,
            };
            let (was, before) = match was {
                State::Gone => {
                    *old = true;
                    continue;
                }
                State::Absent => (None, None),
                State::Here(object, name) => (Some(object), Some(name)),
            };
            let (now, name) = match now {
                State::Gone => {
                    *old = true;
                    continue;
                }
                State::Absent => (None, before),
                State::Here(object, name) => (Some(object), Some(name)),
            };
            if id(&was) == id(&now) {
                continue;
            }
            found.push(Found {
                name: name.unwrap_or_default(),
                sure: match &event.point.mark {
                    Mark::Saved(_) | Mark::Undo { .. } => Sure::Person,
                    Mark::Step { call: Some(_), .. } => Sure::Step,
                    _ => Sure::Turn,
                },
                event,
                was,
                now,
                call: None,
            });
        }
        self.name_steps(&mut found);
        found
    }

    /// Reads the steps that made these changes back out of their chats: what each was asked to
    /// do, and whether it named this file.
    fn name_steps(&self, found: &mut [Found<'_>]) {
        let mut wanted: BTreeMap<PathBuf, HashSet<String>> = BTreeMap::new();
        for step in found.iter() {
            if let Mark::Step { call: Some(id), .. } = &step.event.point.mark {
                let calls = wanted.entry(step.event.file.to_path_buf()).or_default();
                calls.insert(id.clone());
            }
        }
        let calls: HashMap<PathBuf, Given> = wanted
            .into_iter()
            .map(|(file, ids)| {
                let read = lossy(&file).map(|text| calls(&text, &ids));
                (file, read.unwrap_or_default())
            })
            .collect();
        for step in found {
            let Mark::Step { call: Some(id), .. } = &step.event.point.mark else {
                continue;
            };
            let Some((name, args)) = calls.get(step.event.file).and_then(|calls| calls.get(id))
            else {
                continue;
            };
            let folder = &step.event.folder;
            let cwd = folder.top.join(&folder.offset);
            let call = Call {
                title: title(name, args, &cwd),
                targets: crate::permission::extract_targets(name, args, &cwd),
            };
            let this = folder.top.join(&step.name);
            let same = |target: &PathBuf| {
                *target == this || target.canonicalize().is_ok_and(|target| target == this)
            };
            if call.targets.iter().any(same) {
                step.sure = Sure::Named;
            }
            step.call = Some(call);
        }
    }

    fn change(&self, found: Found<'_>, chats: &HashMap<String, String>) -> Change {
        let point = found.event.point;
        let session = session_id(found.event.file);
        let turn = point.turn.clone();
        let a_turn = || turn.clone().unwrap_or_else(|| "a turn".to_owned());
        let (kind, title, note) = match &point.mark {
            Mark::Saved(_) => (HistoryKind::Save, "Saved in an editor".to_owned(), None),
            Mark::Undo { .. } => (HistoryKind::Undo, "Put back by undo".to_owned(), None),
            Mark::Step { .. } => match &found.call {
                Some(call) => (HistoryKind::Step, call.title.clone(), None),
                None => (HistoryKind::Turn, a_turn(), Some(together(point))),
            },
            Mark::End { steps_off, .. } => (HistoryKind::Turn, a_turn(), steps_off.map(steps_row)),
            Mark::Start(_) => (HistoryKind::Turn, a_turn(), None),
        };
        let of = |object: &Option<Object>| {
            let id = &object.as_ref()?.id;
            Some(address("checkpoint", id, &found.name))
        };
        let row = HistoryRow {
            id: format!("{session}:{}", point.entry),
            at: point.at,
            was: of(&found.was),
            now: of(&found.now),
            path: (found.name != self.name).then(|| found.name.clone()),
            chat: chats.get(&session).cloned(),
            turn: turn.filter(|turn| *turn != title),
            elsewhere: found.event.folder.top != self.top,
            session: Some(session),
            kind,
            title,
            note: note.flatten(),
            ..HistoryRow::default()
        };
        Change {
            row,
            was: found.was,
            now: found.now,
        }
    }
}

/// Steps that ran while one snapshot was taken share the next one, which can name none of them.
fn together(point: &Point) -> Option<String> {
    matches!(point.mark, Mark::Step { call: None, .. }).then(|| {
        "[… several steps ran together and share this row, so it names their turn (one snapshot at a time)]".to_owned()
    })
}

fn steps_row(took: u64) -> Option<String> {
    let budget = crate::checkpoint::SNAPSHOT_BUDGET.as_millis();
    Some(format!(
        "[… the last steps of this turn are not told apart: one snapshot of the project took {took} ms, past {budget} ms (snapshot.budget_ms), so they share this row]"
    ))
}

fn id(object: &Option<Object>) -> Option<&str> {
    object.as_ref().map(|object| object.id.as_str())
}

/// Every name git is asked for: each tree, and this file under each of its names in it.
fn asked(events: &[Event<'_>], names: &[String]) -> Vec<String> {
    let mut asked = HashSet::new();
    for event in events {
        for side in [&event.was, &event.now] {
            match side {
                Side::Kept(kept) => asked.extend(kept.clone()),
                Side::Tree(tree) => {
                    let at = |name: &String| within(&event.folder.offset, name);
                    let files = names.iter().filter_map(at);
                    asked.extend(files.map(|at| format!("{tree}:{at}")));
                    asked.insert(tree.clone());
                }
            }
        }
    }
    asked.into_iter().collect()
}

/// The file in `tree` under the newest of its names there.
fn state(held: &HashMap<String, Object>, tree: &str, folder: &Folder, names: &[String]) -> State {
    if !held.contains_key(tree) {
        return State::Gone;
    }
    let here = names.iter().find_map(|name| {
        let at = within(&folder.offset, name)?;
        let object = held.get(&format!("{tree}:{at}"))?;
        (!object.folder).then(|| State::Here(object.clone(), name.clone()))
    });
    here.unwrap_or(State::Absent)
}

/// Each change credited once, surest record first, a window that spans it keeping what is left:
/// two chats in one folder each saw the other's edits, and a save during a turn read as its own.
fn credited(mut found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    let window = |found: &Found<'_>| found.event.point.at.saturating_sub(found.event.since);
    found.sort_by_key(|found| (std::cmp::Reverse(found.sure), window(found)));
    let mut kept: Vec<Found<'_>> = Vec::new();
    for mut one in found {
        let from = one.event.since.saturating_sub(SLACK);
        let to = one.event.point.at.saturating_add(SLACK);
        let mut inside: Vec<&Found<'_>> = kept
            .iter()
            .filter(|other| other.event.folder.top == one.event.folder.top)
            .filter(|other| (from..=to).contains(&other.event.point.at))
            .collect();
        inside.sort_by_key(|other| other.event.point.at);
        for other in &inside {
            if id(&other.was) == id(&one.was) && id(&one.was) != id(&one.now) {
                one.was.clone_from(&other.now);
            }
        }
        for other in inside.iter().rev() {
            if id(&other.now) == id(&one.now) && id(&one.was) != id(&one.now) {
                one.now.clone_from(&other.was);
            }
        }
        if id(&one.was) != id(&one.now) {
            kept.push(one);
        }
    }
    kept
}

/// `<created>_<id>.jsonl`.
fn session_id(file: &Path) -> String {
    let stem = file.file_stem().and_then(|stem| stem.to_str());
    let id = stem.map(|stem| stem.split_once('_').map_or(stem, |(_, id)| id));
    id.unwrap_or_default().to_owned()
}

fn chat_names(found: &[Found<'_>]) -> HashMap<String, String> {
    let dirs: HashSet<&Path> = (found.iter())
        .filter_map(|found| found.event.file.parent())
        .collect();
    dirs.into_iter()
        .flat_map(|dir| yi_session::list_dir(dir).unwrap_or_default())
        .filter_map(|session| Some((session.id, session.name?)))
        .collect()
}

/// Each call's tool and what it was given, by the call's id.
type Given = HashMap<String, (String, serde_json::Map<String, Value>)>;

fn calls(text: &str, ids: &HashSet<String>) -> Given {
    let mut found = HashMap::new();
    let holds = |line: &&str| {
        line.contains(r#""type":"toolCall""#) && ids.iter().any(|id| line.contains(id.as_str()))
    };
    for line in text.lines().filter(holds) {
        let Ok(Mutation::Entry {
            entry:
                Entry::Message {
                    message: AgentMessage::Assistant { content, .. },
                    ..
                },
            ..
        }) = serde_json::from_str::<Mutation>(line)
        else {
            continue;
        };
        for block in content {
            if let Content::ToolCall {
                id,
                name,
                arguments,
                ..
            } = block
                && ids.contains(&id)
            {
                found.insert(id, (name, arguments));
            }
        }
    }
    found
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
