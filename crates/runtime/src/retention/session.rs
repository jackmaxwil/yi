//! What one session leaves beside its transcript, and the one delete that takes all of it.
use std::collections::{BTreeMap, HashSet};
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use yi_types::schedule::ScheduleState;

use super::{Fate, Home, ORPHAN_AFTER, SNAPSHOTS_KEPT, TOMB, folders, is_dead, remove, untouched};
use crate::schedule::{channel::Channel, schedules_root};

const MAIL: &str = "mail-";
/// The stores under the sessions folder, which hold folders by session id and no transcript.
const STORES: [&str; 4] = ["family", "kernels", "schedules", "channels"];
/// A family is never this deep; a walk that gets here met a loop of links and proves nothing.
const DEPTH_MAX: usize = 32;

/// What became of the folder a session's family shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Board {
    Gone,
    /// A live process still writes there: after `/new` it goes on with its first session's.
    InUse,
}

/// Every transcript under `dir`, a child's however deep included; None when a folder is unreadable.
fn transcripts(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) -> Option<()> {
    let read = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(()),
        read => read.ok().filter(|_| depth < DEPTH_MAX)?,
    };
    for entry in read {
        let path = entry.ok()?.path();
        if depth == 0 && STORES.iter().any(|store| path.ends_with(store)) {
            continue;
        }
        // Incident: a link to a disk that is not there read as no folder, so its sessions as deleted.
        if std::fs::metadata(&path).ok()?.is_dir() {
            transcripts(&path, depth.saturating_add(1), found)?;
        } else if path.extension().is_some_and(|ext| ext == "jsonl")
            && !path.to_string_lossy().ends_with(".telemetry.jsonl")
        {
            found.push(path);
        }
    }
    Some(())
}

fn id_in(file: &Path) -> Option<String> {
    let (_, id) = file.file_stem()?.to_str()?.split_once('_')?;
    valid(id)
}

/// Invariant: an id from a file's name joins paths that are deleted, and `..` or none is a store.
fn valid(id: &str) -> Option<String> {
    (yi_session::validate_session_id(id).is_ok()).then(|| id.to_owned())
}

/// None when it cannot be told who is gone: a folder is unreadable, a file's name says no id, or
/// there is no transcript at all, as where the folder is a link to a disk that is not there.
pub(super) fn transcript_ids(sessions: &Path) -> Option<HashSet<String>> {
    let mut found = Vec::new();
    transcripts(sessions, 0, &mut found)?;
    let ids = found.iter().map(|file| id_in(file));
    ids.collect::<Option<HashSet<String>>>()
        .filter(|ids| !ids.is_empty())
}

/// The count and the bytes of every transcript kept, for `yi gc` to say: no sweep removes one.
#[must_use]
pub fn transcripts_size(home: &Path) -> (usize, u64) {
    let mut found = Vec::new();
    let _what_was_read_counts = transcripts(&home.join(".yi/sessions"), 0, &mut found);
    let bytes = (found.iter()).filter_map(|file| std::fs::metadata(file).ok());
    (
        found.len(),
        bytes.fold(0, |sum, meta| sum.saturating_add(meta.len())),
    )
}

/// Deletes session `id` of any project with all it and its children left. Invariant: spills go
/// before the transcript, as no sweep takes them, and the rest after it, as the sweep finishes that.
pub fn delete_session(sessions: &Path, home: &Path, id: &str) -> Result<Board, String> {
    yi_session::validate_session_id(id).map_err(|error| error.to_string())?;
    let mut members = vec![id.to_owned()];
    let file = crate::history::in_any_repo(sessions, id);
    if let Some(file) = &file {
        let mut children = Vec::new();
        let _an_unread_one_is_left_to_the_sweep =
            transcripts(&file.with_extension(""), 1, &mut children);
        members.extend(children.iter().filter_map(|file| id_in(file)));
    }
    let spills = home.join(".yi/spills");
    first_error((members.iter()).map(|member| gone(std::fs::remove_dir_all(spills.join(member)))))?;
    if let Some(file) = file {
        yi_session::delete_session_file(&file).map_err(|error| error.to_string())?;
    }
    crate::runs::close(home, sessions, id);
    let mut board = Board::Gone;
    first_error(members.iter().map(|member| {
        if drop_folders(sessions, member)? == Board::InUse {
            board = Board::InUse;
        }
        Ok(())
    }))?;
    Ok(board)
}

/// Runs every one, so one that fails leaves no other undone.
fn first_error(all: impl Iterator<Item = Result<(), String>>) -> Result<(), String> {
    let mut first = Ok(());
    for next in all {
        first = first.and(next);
    }
    first
}

fn gone(result: std::io::Result<()>) -> Result<(), String> {
    match result {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// The lock on a board no live process uses, `Ok(None)` for one that is not there.
fn unused(board: &Path) -> Result<Option<File>, Board> {
    match File::open(board) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Ok(file) => match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => Err(Board::InUse),
        },
        Err(_) => Err(Board::InUse),
    }
}

/// Invariant: the schedule goes last. A channel's read marks are found through its job ids, and a
/// mark left behind would hold that channel's messages for ever.
fn drop_folders(sessions: &Path, id: &str) -> Result<Board, String> {
    let (board, kernel) = (
        sessions.join("family").join(id),
        sessions.join("kernels").join(id),
    );
    let held = unused(&board);
    if held.is_ok() {
        gone(std::fs::remove_dir_all(&board))?;
        gone(std::fs::remove_dir_all(kernel))?;
    }
    for ext in ["jsonl", "json", "lock"] {
        let mail = sessions.join(format!("channels/{MAIL}{id}.{ext}"));
        gone(std::fs::remove_file(mail))?;
    }
    let clock = schedules_root(sessions).join(id);
    unsubscribe(&clock)?;
    gone(std::fs::remove_dir_all(clock))?;
    Ok(held.err().unwrap_or(Board::Gone))
}

fn unsubscribe(clock: &Path) -> Result<(), String> {
    let path = clock.join("scheduled-jobs.json");
    let state = match std::fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        read => read.map_err(|error| error.to_string())?,
    };
    let state: ScheduleState =
        serde_json::from_slice(&state).map_err(|error| format!("{}: {error}", path.display()))?;
    for job in state.jobs {
        // Asked first: taking back a mark of a channel that is gone would make its lock again.
        if let Some(channel) = (job.channel.map(|sub| Channel::at(sub.path)))
            .filter(|channel| channel.path().with_extension("json").exists())
        {
            channel.unsubscribe(&job.id)?;
        }
    }
    Ok(())
}

/// The session a folder or a mail file under the sessions folder is of.
fn id_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let Some(mail) = name
        .strip_prefix(MAIL)
        .filter(|_| (path.parent()).is_some_and(|dir| dir.ends_with("channels")))
    else {
        return valid(name).filter(|_| path.is_dir());
    };
    valid(mail.rsplit_once('.')?.0)
}

fn kept_for(sessions: &Path) -> BTreeMap<String, Vec<PathBuf>> {
    let mut all: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for store in STORES {
        for path in super::entries(&sessions.join(store)) {
            if let Some(id) = id_of(&path) {
                all.entry(id).or_default().push(path);
            }
        }
    }
    all
}

/// One path for each session that has anything in a store.
pub(super) fn sides(sessions: &Path) -> Vec<PathBuf> {
    let all = kept_for(sessions).into_values();
    all.filter_map(|paths| paths.into_iter().next()).collect()
}

pub(super) fn side_fate(home: &Home<'_>, path: &Path, _: std::time::Duration) -> Fate {
    let Some(id) = id_of(path) else {
        return Fate::Keep;
    };
    let sessions = home.sessions();
    let paths = [
        sessions.join("family").join(&id),
        sessions.join("kernels").join(&id),
        sessions.join("schedules").join(&id),
        sessions.join(format!("channels/{MAIL}{id}.jsonl")),
        sessions.join(format!("channels/{MAIL}{id}.json")),
        sessions.join(format!("channels/{MAIL}{id}.lock")),
    ];
    let quiet =
        (paths.iter().filter(|path| path.exists())).all(|path| untouched(path) > ORPHAN_AFTER);
    Fate::act_if(quiet && home.has_no_transcript(&id) && unused(&paths[0]).is_ok())
}

pub(super) fn drop_side(home: &Home<'_>, path: &Path) -> Result<(), String> {
    let id = id_of(path).ok_or("it names no session")?;
    match drop_folders(&home.sessions(), &id)? {
        Board::Gone => Ok(()),
        Board::InUse => Err("its board is in use".to_owned()),
    }
}

/// The folders of processes that had no session id to keep their files by.
pub(super) fn of_processes(sessions: &Path) -> Vec<PathBuf> {
    let all = folders(sessions).into_iter();
    all.filter(|dir| process_of(dir).is_some()).collect()
}

fn process_of(dir: &Path) -> Option<u32> {
    let pid = dir.file_name()?.to_str()?.strip_prefix("rlm-")?;
    pid.strip_suffix(TOMB).unwrap_or(pid).parse().ok()
}

pub(super) fn process_fate(dir: &Path) -> Fate {
    let mut found = Vec::new();
    let read = transcripts(dir, 1, &mut found).is_some();
    Fate::act_if(
        process_of(dir).is_some_and(is_dead)
            && untouched(dir) > SNAPSHOTS_KEPT
            && read
            && found.is_empty(),
    )
}

pub(super) fn drop_process(dir: &Path) -> Result<(), String> {
    unsubscribe(dir)?;
    remove(dir)
}
