//! A person's unsaved edits, kept under `~/.yi/drafts` from the first key until a save or
//! a drop, so a dead app, worker or machine loses at most what no client had sent yet.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::debug::Place;
use crate::file_cache::Stamp;
use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::{
    AcpDraftChanged, DraftAsk, DraftResult, MAX_DRAFT, Splice, StoredDraft, draft_file, hash,
};

#[must_use]
pub fn drafts_dir(home: &Path) -> PathBuf {
    home.join(".yi/drafts")
}

/// The files under `root` with unsaved words, as they read from there.
pub(crate) fn unsaved_under(home: &Path, root: &Path) -> Vec<String> {
    let dirs = std::fs::read_dir(drafts_dir(home))
        .into_iter()
        .flatten()
        .flatten();
    let drafts = dirs.filter_map(|dir| std::fs::read(dir.path().join("draft.json")).ok());
    let drafts = drafts.filter_map(|bytes| serde_json::from_slice::<StoredDraft>(&bytes).ok());
    let mut files: Vec<String> = drafts
        .filter_map(|draft| {
            Some(
                Path::new(&draft.file)
                    .strip_prefix(root)
                    .ok()?
                    .to_str()?
                    .to_owned(),
            )
        })
        .collect();
    files.sort();
    files
}

/// What moves when the file or its draft does, for a watcher that reads neither.
#[derive(Clone, PartialEq, Eq)]
pub struct Stamps([Option<Stamp>; 2]);

#[must_use]
pub fn stamps(home: &Path, file: &Path) -> Stamps {
    Stamps([file.to_path_buf(), draft_file(home, file)].map(|at| Stamp::of(&at, None)))
}

/// The unsaved edits kept for the file at `file`, a whole path with its links followed.
pub(crate) fn kept(home: &Path, file: &Path) -> Option<StoredDraft> {
    let bytes = std::fs::read(draft_file(home, file)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// What the model is told after it writes a file the person has unsaved edits to.
pub(crate) fn unsaved_row(file: &Path) -> Option<String> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let real = resolved(file).ok()?;
    draft_file(&home, &real).is_file().then(|| {
        let file = file.display();
        format!(
            "[the user has unsaved edits to {file} in their editor: this write is on disk, their text is kept apart and they are asked to settle the two]"
        )
    })
}

/// `file` with links followed; one that is gone is named by the nearest folder still there.
fn resolved(file: &Path) -> std::io::Result<PathBuf> {
    let mut gone = Vec::new();
    for at in file.ancestors() {
        match (at.canonicalize(), at.file_name()) {
            (Ok(real), _) => return Ok(gone.iter().rev().fold(real, |real, name| real.join(name))),
            (Err(error), Some(name)) if error.kind() == ErrorKind::NotFound => gone.push(name),
            (Err(error), _) => return Err(error),
        }
    }
    Err(ErrorKind::NotFound.into())
}

/// One file as the host reads it for a draft: its bytes' hash and its text with `\n` ends.
struct Disk {
    hash: String,
    text: String,
    crlf: bool,
}

enum Found {
    Text(Disk),
    Gone,
    ReadOnly(String),
}

impl Found {
    fn hash(&self) -> Option<String> {
        match self {
            Self::Text(disk) => Some(disk.hash.clone()),
            Self::Gone | Self::ReadOnly(_) => None,
        }
    }
}

fn disk(bytes: Vec<u8>) -> Result<Disk, String> {
    let hash = hash(&bytes);
    let text = String::from_utf8(bytes).ok().filter(|t| !t.contains('\0'));
    let text = text.ok_or("this file is not UTF-8 text, so it is shown and not edited")?;
    let ends = text.matches('\n').count();
    // Invariant: only a file whose every line ends `\r\n` is read without its `\r`s; a mixed one
    // keeps them in its text, so a save never touches a line the person did not.
    let crlf = ends > 0 && text.matches("\r\n").count() == ends;
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    Ok(Disk { hash, text, crlf })
}

fn read(mut file: &File) -> std::io::Result<Found> {
    let size = file.metadata()?.len();
    let cap = u64::try_from(MAX_DRAFT).unwrap_or(u64::MAX);
    if size > cap {
        return Ok(Found::ReadOnly(format!(
            "this file is {size} bytes; one past {cap} bytes (MAX_DRAFT) is shown and not edited"
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(match disk(bytes) {
        Ok(disk) => Found::Text(disk),
        Err(why) => Found::ReadOnly(why),
    })
}

fn look(gate: &ReadGate, file: &Path) -> Result<Found, String> {
    // Opening a FIFO blocks until it has a writer, so the kind is asked first.
    match std::fs::metadata(file) {
        Ok(meta) if meta.is_dir() => return Err("this is a folder".to_owned()),
        Ok(meta) if !meta.is_file() => return Err("this is not a regular file".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Found::Gone),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    gate.open(file, &[])
        .and_then(|file| read(&file))
        .map_err(|error| error.to_string())
}

/// `path` under `root` by its real place, and as it reads from there; a link out is refused.
fn placed(root: &Path, path: &str) -> Result<(PathBuf, String), String> {
    let outside = || format!("{path} is outside this session's folder, so it is not edited here");
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let file = resolved(&root.join(path)).map_err(|error| format!("{path}: {error}"))?;
    let under = file.strip_prefix(&root).map_err(|_| outside())?;
    let shown = under.to_str().ok_or("the path is not UTF-8")?.to_owned();
    Ok((file, shown))
}

struct Slot {
    at: PathBuf,
    file: PathBuf,
}

impl Slot {
    fn dir(&self) -> &Path {
        self.at.parent().unwrap_or(&self.at)
    }

    fn load(&self) -> Result<Option<StoredDraft>, String> {
        let at = &self.at;
        let bytes = match std::fs::read(at) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", at.display())),
        };
        // A draft that does not parse is left where it is and said, never written over.
        let draft = serde_json::from_slice(&bytes)
            .map_err(|error| format!("the kept draft {} is damaged: {error}", at.display()))?;
        Ok(Some(draft))
    }

    fn keep(&self, draft: &StoredDraft) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("the draft was not kept: {error}");
        yi_session::create_owner_only_dir(self.dir()).map_err(failed)?;
        let bytes = serde_json::to_vec(draft).map_err(|error| failed(error.into()))?;
        yi_session::replace_file(&self.at, &bytes).map_err(failed)
    }

    fn drop_draft(&self) -> Result<(), String> {
        match std::fs::remove_dir_all(self.dir()) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(format!("the draft was not removed: {error}"))
            }
            _ => Ok(()),
        }
    }

    fn write(&self, gate: &ReadGate, draft: &StoredDraft) -> Result<Written, String> {
        let bytes = match draft.crlf {
            true => draft
                .text
                .replace("\r\n", "\n")
                .replace('\n', "\r\n")
                .into_bytes(),
            false => draft.text.clone().into_bytes(),
        };
        let saved = Written::Saved(hash(&bytes));
        let failed = |error: std::io::Error| format!("the file was not saved: {error}");
        let there = look(gate, &self.file)?.hash();
        if there == Some(hash(&bytes)) {
            return Ok(saved);
        }
        if there != draft.base {
            return Ok(Written::Moved);
        }
        if let Some(folder) = self.file.parent().filter(|_| there.is_none()) {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        let file = gate.open_write(&self.file, &[]).map_err(failed)?;
        // Invariant: judged and written through one handle, whose name is checked again at the
        // rename, so a file put there meanwhile is never the one replaced.
        let opened = read(&file).map_err(failed)?.hash();
        if opened != draft.base.clone().or_else(|| Some(hash(b""))) {
            return Ok(Written::Moved);
        }
        yi_tools::overwrite(&file, &self.file, &bytes).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        Ok(saved)
    }
}

enum Written {
    Saved(String),
    /// The file is not the one the draft began from; nothing was written.
    Moved,
}

/// How a file and its draft stand, `whole` with their texts.
fn standing(path: String, draft: Option<&StoredDraft>, found: &Found, whole: bool) -> DraftResult {
    let disk = found.hash();
    let mut result = DraftResult {
        path,
        disk: disk.clone(),
        ..DraftResult::default()
    };
    let theirs = match found {
        Found::Text(disk) => Some(&disk.text),
        Found::Gone | Found::ReadOnly(_) => None,
    };
    if let Some(draft) = draft {
        result.hash = hash(draft.text.as_bytes());
        result.base.clone_from(&draft.base);
        result.dirty = true;
        if whole {
            result.text = Some(draft.text.clone());
            result.was = Some(draft.was.clone());
            result.theirs = theirs.filter(|_| disk != draft.base).cloned();
        }
        return result;
    }
    result.base = disk;
    let text = theirs.map(String::as_str).unwrap_or_default();
    result.hash = hash(text.as_bytes());
    match found {
        Found::ReadOnly(why) => result.read_only = Some(why.clone()),
        Found::Gone => result.read_only = Some("this file is gone".to_owned()),
        Found::Text(_) => {}
    }
    result.text = whole.then(|| text.to_owned());
    result
}

/// Answers one `_yi/draft` ask about `path` under `root`, a project's own folder.
pub fn answer(home: &Path, root: &Path, path: &str, ask: DraftAsk) -> Result<DraftResult, String> {
    let place = Place {
        home: home.to_path_buf(),
        root: root.to_path_buf(),
        project: root.to_path_buf(),
    };
    answer_in(&place, path, ask)
}

/// [`answer`] for a checkout of a project, whose breakpoints move with the lines an ask moves.
pub fn answer_in(place: &Place, path: &str, ask: DraftAsk) -> Result<DraftResult, String> {
    let (home, root) = (place.home.as_path(), place.root.as_path());
    // ponytail: one lock for every draft on this machine; a lock a file if saves ever queue.
    let _lock = yi_session::lock_file(&drafts_dir(home).with_extension("lock"))
        .map_err(|error| format!("the drafts are not reachable: {error}"))?;
    let (file, path) = placed(root, path)?;
    let at = draft_file(home, &file);
    let slot = Slot { at, file };
    let gate = ReadGate::new(&CatastrophicContext::detect(root));
    let (draft, found) = (slot.load()?, look(&gate, &slot.file)?);
    let text = |found: &Found| match found {
        Found::Text(disk) => disk.text.clone(),
        Found::Gone | Found::ReadOnly(_) => String::new(),
    };
    // The debugger reads the set again and says what is wrong with it, so an edit never fails here.
    let moved = |was: &str, now: &str| {
        let _said_by_the_debugger = crate::debug::moved(place, &slot.file, (was, now));
    };
    let stale = |draft: Option<&StoredDraft>, path: String| DraftResult {
        stale: true,
        ..standing(path, draft, &found, true)
    };
    match ask {
        DraftAsk::Open => Ok(standing(path, draft.as_ref(), &found, true)),
        DraftAsk::Drop { hash: seen } => {
            if let Some(kept) = &draft {
                if hash(kept.text.as_bytes()) != seen {
                    return Ok(stale(Some(kept), path));
                }
                moved(&kept.text, &text(&found));
            }
            slot.drop_draft()?;
            Ok(standing(path, None, &found, true))
        }
        DraftAsk::Keep { disk } => {
            let Some(mut draft) = draft else {
                return Ok(standing(path, None, &found, true));
            };
            if let Found::ReadOnly(why) = &found {
                return Err(why.clone());
            }
            if disk == found.hash() {
                draft.base = disk;
                draft.was = String::new();
                if let Found::Text(disk) = &found {
                    (draft.was, draft.crlf) = (disk.text.clone(), disk.crlf);
                }
                slot.keep(&draft)?;
            }
            Ok(standing(path, Some(&draft), &found, true))
        }
        DraftAsk::Edit {
            at,
            cut,
            put,
            over,
            hash: want,
            was,
            base,
        } => {
            let began = draft.is_none();
            let mut next = match (draft.clone(), &found) {
                (Some(draft), _) => draft,
                (None, Found::ReadOnly(why)) => return Err(why.clone()),
                (None, Found::Gone) => StoredDraft::default(),
                (None, Found::Text(disk)) => StoredDraft {
                    base: Some(disk.hash.clone()),
                    was: disk.text.clone(),
                    text: disk.text.clone(),
                    crlf: disk.crlf,
                    ..StoredDraft::default()
                },
            };
            // Invariant: the splice names no text it cuts, so the text it was made on is checked too.
            let held = hash(next.text.as_bytes()) == over;
            let edited = Splice { at, cut, put }.apply(&next.text).filter(|_| held);
            let Some(text) = edited.filter(|text| hash(text.as_bytes()) == want) else {
                return Ok(stale(draft.as_ref(), path));
            };
            if text.len() > MAX_DRAFT {
                let (kept, cap) = (text.len(), MAX_DRAFT);
                return Err(format!(
                    "the text would be {kept} bytes; one past {cap} bytes (MAX_DRAFT) is not edited"
                ));
            }
            let before = std::mem::replace(&mut next.text, text);
            next.file = slot.file.to_string_lossy().into_owned();
            if let Some(was) = was.filter(|_| began) {
                (next.was, next.base) = (was, base);
            } else if began && matches!(found, Found::Gone) {
                return Ok(stale(None, path));
            }
            if next.text == next.was && next.base == found.hash() {
                slot.drop_draft()?;
                moved(&before, &next.text);
                return Ok(standing(path, None, &found, false));
            }
            slot.keep(&next)?;
            moved(&before, &next.text);
            Ok(standing(path, Some(&next), &found, false))
        }
        DraftAsk::Save { hash: want } => {
            let Some(draft) = draft else {
                let clean = standing(path.clone(), None, &found, false);
                return Ok(match clean.hash == want {
                    true => clean,
                    false => stale(None, path),
                });
            };
            if hash(draft.text.as_bytes()) != want {
                return Ok(stale(Some(&draft), path));
            }
            match slot.write(&gate, &draft)? {
                Written::Saved(disk) => {
                    slot.drop_draft()?;
                    Ok(DraftResult {
                        path,
                        hash: want,
                        base: Some(disk.clone()),
                        disk: Some(disk),
                        ..DraftResult::default()
                    })
                }
                Written::Moved => {
                    let now = look(&gate, &slot.file)?;
                    let mut moved = standing(path, Some(&draft), &now, true);
                    (moved.text, moved.was) = (None, None);
                    Ok(moved)
                }
            }
        }
    }
}

#[must_use]
pub fn changed(result: &DraftResult) -> AcpDraftChanged {
    AcpDraftChanged {
        path: result.path.clone(),
        hash: result.hash.clone(),
        disk: result.disk.clone(),
        dirty: result.dirty,
        ..AcpDraftChanged::default()
    }
}
