//! What a Yi writes itself of a sealed git file, noted for the other Yis of this home: each took it
//! for a stranger's and put it back, and the two undid each other's settings without end.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use yi_types::draft::hash;

use super::git::HOST_RUN_BY_GIT;
use super::seal::{Saved, saved};

/// A folder per sealed path. Among the key stores, so no contained process and no file tool of the
/// model's reads or writes it.
pub const HOST_NOTES: &str = ".yi/seals";

/// Writes of Yi's one after another that another Yi may have missed and still follows.
const CHAIN_MAX: usize = 64;

/// What a note calls a file that is not there.
const ABSENT: &str = "absent";

fn hash_of(saved: &Saved) -> Option<String> {
    match saved {
        Saved::File { bytes, mode } => {
            Some(hash(&[format!("{mode:o}\0").as_bytes(), bytes].concat()))
        }
        Saved::Absent => Some(ABSENT.to_owned()),
        _ => None,
    }
}

fn place(notes: &Path, path: &Path) -> PathBuf {
    let name = hash(path.as_os_str().as_encoded_bytes());
    notes.join(name).join("wrote")
}

/// The hashes noted for `path`, oldest first. Invariant: a note that cannot be read, or that names
/// another file, says nothing, and what it was for is put back.
fn chain(notes: &Path, path: &Path) -> Vec<String> {
    let kept = std::fs::read_to_string(place(notes, path)).unwrap_or_default();
    let mut fields = kept.split('\0');
    match fields.next() == Some(&*path.to_string_lossy()) {
        true => fields.map(str::to_owned).collect(),
        false => Vec::new(),
    }
}

/// Whether Yis led `path` from `was` to `now` and no further. Invariant: `was` is what the asking
/// Yi sealed, so a text put back from before a person's edit is refused though Yi once wrote it.
pub(super) fn follows(notes: &Path, path: &Path, was: &Saved, now: &Saved) -> bool {
    let chain = chain(notes, path);
    let led = chain.split_last().zip(hash_of(was).zip(hash_of(now)));
    led.is_some_and(|((last, before), (was, now))| *last == now && before.contains(&was))
}

/// Invariant: `now` is what Yi made of `was` itself, never what is on disk after a program ran.
pub(super) fn note(notes: &Path, path: &Path, was: &Saved, now: &Saved) -> Result<(), String> {
    let hashes = hash_of(was).zip(hash_of(now));
    let (was, now) = hashes.ok_or("git's settings here are no plain file")?;
    keep(notes, path, was, now)
}

fn keep(notes: &Path, path: &Path, was: String, now: String) -> Result<(), String> {
    let mut chain = chain(notes, path);
    if chain.last() != Some(&was) {
        chain = vec![was];
    }
    chain.push(now);
    chain.drain(..chain.len().saturating_sub(CHAIN_MAX));
    let text = format!("{}\0{}", path.to_string_lossy(), chain.join("\0"));
    let at = place(notes, path);
    let new = at.with_extension(std::process::id().to_string());
    std::fs::create_dir_all(at.parent().unwrap_or(notes))
        .and_then(|()| std::fs::write(&new, text))
        .and_then(|()| std::fs::rename(&new, &at))
        .map_err(|error| format!("{}: {error}", at.display()))
}

/// Notes the admin dir that `git worktree add` is about to make for `tree` in the git dir `common`.
pub fn host_adds(home: &Path, common: &Path, tree: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let dir = common.canonicalize().map_err(failed)?.join("worktrees");
    let name = tree.file_name().ok_or("the worktree has no name")?;
    let up = tree.parent().ok_or("the worktree has no parent")?;
    let gitdir = up.canonicalize().map_err(failed)?.join(name).join(".git");
    let mut free = dir.join(name);
    // Git counts up from the folder's own name until one is free.
    for n in 1_u32.. {
        if std::fs::symlink_metadata(&free).is_err() {
            break;
        }
        free.set_file_name([name, OsStr::new(&n.to_string())].join(OsStr::new("")));
    }
    let text = [gitdir.as_os_str().as_encoded_bytes(), b"\n"].concat();
    keep(
        &home.join(HOST_NOTES),
        &free,
        ABSENT.to_owned(),
        hash(&text),
    )
}

/// Whether the new admin dir `at` is one a Yi noted, for the tree it noted, with nothing of its own
/// for the host's git to run. Git writes its files one by one, so one not there yet is no fault.
pub(super) fn added(notes: &Path, at: &Path) -> bool {
    let bytes = |leaf: &str| match saved(&at.join(leaf)) {
        Saved::Absent => Some(None),
        Saved::File { bytes, .. } => Some(Some(bytes)),
        _ => None,
    };
    let chain = chain(notes, at);
    let real = std::fs::symlink_metadata(at).is_ok_and(|meta| meta.is_dir());
    let sound = |leaf: &&str| match (*leaf, bytes(leaf)) {
        (_, Some(None)) => true,
        ("gitdir", Some(Some(text))) => chain.last() == Some(&hash(&text)),
        ("commondir", Some(Some(text))) => text == b"../..\n",
        _ => false,
    };
    real && !chain.is_empty() && HOST_RUN_BY_GIT.iter().all(sound)
}
