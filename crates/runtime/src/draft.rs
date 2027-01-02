//! A person's unsaved edits, kept under `~/.yi/drafts` from the first key until a save or
//! a drop, so a dead app, worker or machine loses at most what no client had sent yet.

pub mod edits;

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

mod bring;
mod settle;

pub use bring::{bring, bring_telling};
pub use settle::settle;

use crate::file_cache::Stamp;
use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::{
    AcpDraftChanged, DraftAsk, DraftResult, GONE, MAX_DRAFT, Splice, StoredDraft, draft_file, hash,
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

impl Stamps {
    /// These with the file as `before` had it: a change to it during the ask is still one to tell.
    #[must_use]
    pub fn since(self, before: Self) -> Self {
        let ([file, _], [_, draft]) = (before.0, self.0);
        Self([file, draft])
    }
}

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
pub(crate) struct Disk {
    hash: String,
    pub(crate) text: String,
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

pub(crate) fn disk(bytes: Vec<u8>) -> Result<Disk, String> {
    let hash = hash(&bytes);
    let text = String::from_utf8(bytes).ok().filter(|t| !t.contains('\0'));
    let text = text.ok_or("this file is not UTF-8 text, so it is shown and not edited")?;
    let (text, crlf) = reads_as(text);
    Ok(Disk { hash, text, crlf })
}

/// A file's words as an editor holds them, and whether its every line ends `\r\n`: only then are
/// the `\r`s left out, so a save never touches a line of a mixed file the person did not.
pub(crate) fn reads_as(text: String) -> (String, bool) {
    let ends = text.matches('\n').count();
    // A `\r` before the `\r\n` would be lost on the way back.
    let whole = ends > 0 && !text.contains("\r\r\n");
    match whole && text.matches("\r\n").count() == ends {
        true => (text.replace("\r\n", "\n"), true),
        false => (text, false),
    }
}

/// Every draft kept of a file under `root`, by the file's real path. One that does not parse is
/// passed over: its file is searched as it is on disk.
pub(crate) fn drafts(home: &Path, root: &Path) -> HashMap<PathBuf, StoredDraft> {
    let kept = std::fs::read_dir(drafts_dir(home)).into_iter().flatten();
    kept.flatten()
        .filter_map(|entry| {
            let bytes = std::fs::read(entry.path().join("draft.json")).ok()?;
            let draft: StoredDraft = serde_json::from_slice(&bytes).ok()?;
            let file = PathBuf::from(&draft.file);
            file.starts_with(root).then_some((file, draft))
        })
        .collect()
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

/// Opening a FIFO blocks until it has a writer, so the kind is asked first; `None` is a file gone.
fn kind(file: &Path) -> Result<Option<()>, String> {
    match std::fs::metadata(file) {
        Ok(meta) if meta.is_dir() => Err("this is a folder".to_owned()),
        Ok(meta) if !meta.is_file() => Err("this is not a regular file".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
        Ok(_) => Ok(Some(())),
    }
}

fn look(gate: &ReadGate, file: &Path) -> Result<Found, String> {
    if kind(file)?.is_none() {
        return Ok(Found::Gone);
    }
    gate.open(file, &[])
        .and_then(|file| read(&file))
        .map_err(|error| error.to_string())
}

/// The file's bytes as they are; `None` where it is gone.
pub(crate) fn bytes(gate: &ReadGate, file: &Path) -> Result<Option<Vec<u8>>, String> {
    if kind(file)?.is_none() {
        return Ok(None);
    }
    let opened = gate.open(file, &[]).map_err(|error| error.to_string())?;
    let size = opened.metadata().map_err(|error| error.to_string())?.len();
    if usize::try_from(size).map_or(true, |size| size > MAX_DRAFT) {
        return Err(format!(
            "the file is {size} bytes; one past {MAX_DRAFT} bytes (MAX_DRAFT) is not compared"
        ));
    }
    let mut bytes = Vec::new();
    (&opened)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(Some(bytes))
}

/// `path` under `root` by its real place, and as it reads from there; a link out is refused, and
/// so is what git keeps for itself, of this repository or one inside it.
pub(crate) fn placed(root: &Path, path: &str) -> Result<(PathBuf, String), String> {
    let outside = || format!("{path} is outside this session's folder, so it is not opened here");
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let file = resolved(&root.join(path)).map_err(|error| format!("{path}: {error}"))?;
    let under = file.strip_prefix(&root).map_err(|_| outside())?;
    let mut parts = under.components();
    if parts.any(|part| part.as_os_str().eq_ignore_ascii_case(".git")) {
        return Err(format!(
            "{path} is a protected path: git keeps it, so it is not edited here"
        ));
    }
    let shown = under.to_str().ok_or("the path is not UTF-8")?.to_owned();
    Ok((file, shown))
}

/// The text of `file`, once opened, as an editor holds it: `\n` ends, and nothing past what one
/// edits.
pub(crate) fn file_text(file: &Path, opened: std::io::Result<File>) -> Result<String, String> {
    let name = file.display();
    let opened = opened.map_err(|error| format!("{name}: {error}"))?;
    match read(&opened).map_err(|error| format!("{name}: {error}"))? {
        Found::Text(disk) => Ok(disk.text),
        Found::Gone => Err(format!("{name} is gone")),
        Found::ReadOnly(why) => Err(why),
    }
}

/// The unsaved text kept for `file`, its links already followed.
pub(crate) fn unsaved_text(home: &Path, file: &Path) -> Option<String> {
    let at = draft_file(home, file);
    let slot = Slot {
        at,
        file: file.to_path_buf(),
    };
    Some(slot.load().ok()??.text)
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

    fn write(
        &self,
        gate: &ReadGate,
        draft: &StoredDraft,
        saved: &mut Option<Saved>,
    ) -> Result<Written, String> {
        let ended = |text: &str| match draft.crlf {
            true => text.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => text.to_owned(),
        };
        let bytes = ended(&draft.text).into_bytes();
        let done = Written::Saved(hash(&bytes));
        let failed = |error: std::io::Error| format!("the file was not saved: {error}");
        let there = look(gate, &self.file)?.hash();
        if there == Some(hash(&bytes)) {
            return Ok(done);
        }
        if there != draft.base {
            return Ok(Written::Moved);
        }
        if let Some(folder) = self.file.parent().filter(|_| there.is_none()) {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        let file = gate.open_write(&self.file, &[]).map_err(failed)?;
        // Invariant: `file` is the one under the session's folder. Its folder may have become a
        // link out since it was placed; one swapped later is caught by name at the rename.
        if resolved(&self.file).map_err(failed)? != self.file {
            return Err(
                "the file was not saved: its folder is a link to another place now".to_owned(),
            );
        }
        // Invariant: judged and written through one handle, whose name is checked again at the
        // rename, so a file put there meanwhile is never the one replaced.
        let opened = read(&file).map_err(failed)?.hash();
        if opened != draft.base.clone().or_else(|| Some(hash(b""))) {
            return Ok(Written::Moved);
        }
        yi_tools::overwrite(&file, &self.file, &bytes).map_err(failed)?;
        let was = draft.base.is_some().then(|| ended(&draft.was).into_bytes());
        *saved = Some(Saved {
            was,
            now: bytes,
            at: yi_session::now_ms(),
        });
        Ok(done)
    }
}

/// A save that wrote the file: its bytes before, if it was there, and after. Invariant: `at` is
/// taken under the drafts' lock, so two saves of one file are told apart in the order they landed.
pub struct Saved {
    pub was: Option<Vec<u8>>,
    pub now: Vec<u8>,
    pub at: u64,
}

pub type Wrote<'a> = &'a mut dyn FnMut(&Saved);

enum Written {
    Saved(String),
    /// The file is not the one the draft began from; nothing was written.
    Moved,
}

/// The branch being brought in, for a draft that is a file's part of that merge.
fn merging(draft: &StoredDraft) -> Option<&str> {
    let settling = draft.settling.as_ref()?;
    Some(&settling.merging.as_ref()?.from)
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
        result.merging = merging(draft).map(str::to_owned);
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
        Found::Gone => result.read_only = Some(GONE.to_owned()),
        Found::Text(_) => {}
    }
    result.text = whole.then(|| text.to_owned());
    result
}

// ponytail: one lock for every draft on this machine; a lock a file if saves ever queue.
pub(crate) fn lock(home: &Path) -> Result<File, String> {
    yi_session::lock_file(&drafts_dir(home).with_extension("lock"))
        .map_err(|error| format!("the drafts are not reachable: {error}"))
}

/// Whether the draft in `dir` says what its file says and nothing else is kept beside it. One
/// whose file is gone is the only copy of its words.
pub(crate) fn is_in_its_file(dir: &Path) -> bool {
    let alone = std::fs::read_dir(dir)
        .is_ok_and(|all| all.flatten().all(|one| one.file_name() == "draft.json"));
    let kept = std::fs::read(dir.join("draft.json")).ok();
    let kept = kept.and_then(|bytes| serde_json::from_slice::<StoredDraft>(&bytes).ok());
    kept.filter(|kept| alone && kept.settling.is_none())
        .is_some_and(|kept| {
            let file = Path::new(&kept.file);
            matches!(kind(file), Ok(Some(())))
                && file_text(file, File::open(file)).is_ok_and(|text| text == kept.text)
        })
}

/// [`is_in_its_file`] asked again with no one typing, and the draft gone if so.
pub(crate) fn drop_if_in_its_file(home: &Path, dir: &Path) -> Result<(), String> {
    let _typing_waits = lock(home)?;
    match is_in_its_file(dir) {
        true => std::fs::remove_dir_all(dir).map_err(|error| error.to_string()),
        false => Err("it holds unsaved words".to_owned()),
    }
}

/// Answers one `_yi/draft` ask about `path` under `root`.
pub fn answer(home: &Path, root: &Path, path: &str, ask: DraftAsk) -> Result<DraftResult, String> {
    answer_telling(home, root, path, ask, &mut |_| {})
}

/// [`answer`] that tells `wrote` of a save once it has landed. Invariant: the lock is let go
/// first, so what is done with one save holds up no one's typing.
pub fn answer_telling(
    home: &Path,
    root: &Path,
    path: &str,
    ask: DraftAsk,
    wrote: Wrote<'_>,
) -> Result<DraftResult, String> {
    let mut saved = None;
    let answer = answer_locked(home, root, path, ask, &mut saved);
    if let Some(saved) = &saved {
        wrote(saved);
    }
    answer
}

fn answer_locked(
    home: &Path,
    root: &Path,
    path: &str,
    ask: DraftAsk,
    saved: &mut Option<Saved>,
) -> Result<DraftResult, String> {
    let reads = matches!(ask, DraftAsk::Open | DraftAsk::Peek);
    let mut _lock = (!reads).then(|| lock(home)).transpose()?;
    let (file, path) = placed(root, path)?;
    let at = draft_file(home, &file);
    let slot = Slot { at, file };
    let gate = ReadGate::new(&CatastrophicContext::detect(root));
    let stand = || Ok::<_, String>((slot.load()?, look(&gate, &slot.file)?));
    let (mut draft, mut found) = stand()?;
    // A save writes the file and then drops its draft: between the two they look like a clash.
    if reads && (draft.as_ref()).is_some_and(|draft| draft.base != found.hash()) {
        _lock = Some(lock(home)?);
        (draft, found) = stand()?;
    }
    let stale = |draft: Option<&StoredDraft>, path: String| DraftResult {
        stale: true,
        ..standing(path, draft, &found, true)
    };
    // Invariant: a merge's draft is written by finishing the merge alone, so no save, and no
    // answer an older app gives its bar, puts half a merge in the folder.
    let part = draft.as_ref().and_then(merging);
    if let Some(from) = part.filter(|_| bring::under_way(home, root)) {
        match &ask {
            DraftAsk::Save { .. } => {
                let mut held = standing(path, draft.as_ref(), &found, true);
                (held.text, held.was) = (None, None);
                return Ok(held);
            }
            DraftAsk::Keep { .. } | DraftAsk::Drop { .. } => {
                return Err(format!(
                    "{path} is part of bringing {from} in: finish that or abandon it"
                ));
            }
            DraftAsk::Open | DraftAsk::Peek | DraftAsk::Edit { .. } => {}
        }
    }
    match ask {
        DraftAsk::Open | DraftAsk::Peek => Ok(standing(path, draft.as_ref(), &found, true)),
        DraftAsk::Drop { hash: seen } => {
            if let Some(kept) = draft.filter(|draft| hash(draft.text.as_bytes()) != seen) {
                return Ok(stale(Some(&kept), path));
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
                draft.settling = None;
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
            if let Some(settling) = &mut next.settling {
                yi_types::settle::typed(&mut settling.pieces, &text);
            }
            next.text = text;
            next.file = slot.file.to_string_lossy().into_owned();
            if let Some(was) = was.filter(|_| began) {
                (next.was, next.base) = (was, base);
            } else if began && matches!(found, Found::Gone) {
                return Ok(stale(None, path));
            }
            if next.text == next.was && next.base == found.hash() {
                slot.drop_draft()?;
                return Ok(standing(path, None, &found, false));
            }
            slot.keep(&next)?;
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
            match slot.write(&gate, &draft, saved)? {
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
