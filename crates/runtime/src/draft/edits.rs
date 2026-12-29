//! `_yi/edits`: a proposed change to several files, made only once every one of them is known to
//! hold the text it was proposed on, in the person's draft of a file where one is kept.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::Path;

use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::{MAX_DRAFT, Splice, StoredDraft, draft_file, hash};
use yi_types::edits::{Edit, EditState, EditedFile, EditsAsk, EditsKind, EditsResult, FileEdits};
use yi_types::search::SEARCH_TOTAL;
use yi_types::settle::Settling;

use super::{Found, Saved, Slot, Written, lock, look, placed};
use crate::lane::hostgit::writes::{By, hold};

/// Bytes of diffs one preview carries over all its files.
pub const PREVIEW_BYTES: usize = 512 * 1024;
/// Files one set changes: a search lists no more matches than this, so no more files.
pub const EDITS_FILES: usize = SEARCH_TOTAL;

const MERGING: &str =
    "A merge is writing this folder just now, so nothing was changed. Try again in a moment.";

const UNSETTLED: &str = "it has changes still to settle where this one goes; settle those first";

/// One file of the proposal, checked and worked out before anything is written.
struct Planned {
    slot: Slot,
    path: String,
    before: String,
    draft: StoredDraft,
    /// The person's unsaved text is what changes.
    unsaved: bool,
    edits: usize,
    /// What of it is not made, and why.
    why: Option<String>,
    undo: Vec<Edit>,
}

enum Plan {
    Ready(Box<Planned>),
    /// The state, the hash of the text there, and why.
    Stopped(EditState, String, Option<String>),
}

fn ended(put: &str, crlf: bool) -> String {
    match crlf {
        true => put.replace("\r\n", "\n"),
        false => put.to_owned(),
    }
}

/// Makes `edits` in the pieces of a text being settled; the ones it can, and what is said of the
/// others. Invariant: one at a time from the last, as one change over two pieces makes them one.
fn settled<'a>(
    settling: &mut Settling,
    mut edits: Vec<&'a Edit>,
    crlf: bool,
) -> (Vec<&'a Edit>, Option<String>) {
    let all = edits.len();
    edits.sort_by_key(|edit| Reverse((edit.at, edit.cut)));
    edits.retain(|edit| {
        let Edit { at, cut, put, .. } = edit;
        let (at, cut, put) = (*at, *cut, ended(put, crlf));
        yi_types::settle::edited(&mut settling.pieces, Splice { at, cut, put })
    });
    let made = edits.len();
    let why = (made < all).then(|| {
        format!(
            "[… {made} of {all} made here: the rest are in changes still to settle; settle those, then search again]"
        )
    });
    (edits, why)
}

/// The text with `edits` made and the edits that put it back, or why they do not fit it.
/// `crlf`: the file's every line ends `\r\n`, which its text holds as `\n`.
fn edited(text: &str, edits: &[&Edit], crlf: bool) -> Result<(String, Vec<Edit>), String> {
    let mut edits = edits.to_vec();
    edits.sort_by_key(|edit| (edit.at, edit.cut));
    let mut out = String::with_capacity(text.len());
    let mut undo = Vec::with_capacity(edits.len());
    let mut from = 0_usize;
    for edit in edits {
        let end = edit
            .at
            .checked_add(edit.cut)
            .ok_or("an edit is out of the text")?;
        let (Some(kept), Some(cut)) = (text.get(from..edit.at), text.get(edit.at..end)) else {
            let (at, cut) = (edit.at, edit.cut);
            return Err(format!(
                "the edit of {cut} bytes at {at} overlaps another, ends past the text or splits a character"
            ));
        };
        out.push_str(kept);
        // The file's own line ends are put back when it is written; an undo carries them, for a
        // file left with no line to tell them by.
        let put = ended(&edit.put, crlf);
        undo.push(Edit {
            id: edit.id.clone(),
            at: out.len(),
            cut: put.len(),
            put: match crlf {
                true => cut.replace('\n', "\r\n"),
                false => cut.to_owned(),
            },
        });
        out.push_str(&put);
        from = end;
    }
    out.push_str(text.get(from..).unwrap_or_default());
    if out.len() > MAX_DRAFT {
        let kept = out.len();
        return Err(format!(
            "the text would be {kept} bytes; one past {MAX_DRAFT} bytes (MAX_DRAFT) is not edited"
        ));
    }
    Ok((out, undo))
}

fn plan(
    home: &Path,
    root: &Path,
    gate: &ReadGate,
    asked: &FileEdits,
    keep: Option<&BTreeSet<&str>>,
    whole: bool,
) -> Plan {
    let refused = |why: String| Plan::Stopped(EditState::Refused, String::new(), Some(why));
    let (file, path) = match placed(root, &asked.path) {
        Ok(placed) => placed,
        Err(why) => return refused(why),
    };
    let slot = Slot {
        at: draft_file(home, &file),
        file,
    };
    let (kept, found) = match slot
        .load()
        .and_then(|kept| Ok((kept, look(gate, &slot.file)?)))
    {
        Ok(read) => read,
        Err(why) => return refused(why),
    };
    let unsaved = kept.is_some();
    let mut draft = match (kept, found) {
        (Some(draft), _) => draft,
        (None, Found::Text(disk)) => StoredDraft {
            file: slot.file.to_string_lossy().into_owned(),
            base: Some(disk.hash),
            was: disk.text.clone(),
            text: disk.text,
            crlf: disk.crlf,
            ..StoredDraft::default()
        },
        (None, Found::ReadOnly(why)) => return refused(why),
        (None, Found::Gone) => {
            let why = "this file is gone".to_owned();
            return Plan::Stopped(EditState::Moved, String::new(), Some(why));
        }
    };
    let now = hash(draft.text.as_bytes());
    if asked.hash.as_ref().is_some_and(|hash| *hash != now) {
        return Plan::Stopped(EditState::Moved, now, None);
    }
    // Judged as the write will be, so a file no write reaches stops the whole before any is made.
    if !unsaved && let Err(error) = gate.open_write(&slot.file, &[]) {
        return refused(error.to_string());
    }
    let kept = |edit: &&Edit| keep.is_none_or(|keep| keep.contains(edit.id.as_str()));
    let mut edits: Vec<&Edit> = asked.edits.iter().filter(kept).collect();
    let mut made = edited(&draft.text, &edits, draft.crlf);
    let mut why = None;
    if let (Ok(_), Some(settling)) = (&made, &mut draft.settling) {
        let all = edits.len();
        (edits, why) = settled(settling, edits, draft.crlf);
        if whole && edits.len() < all {
            return refused(UNSETTLED.to_owned());
        }
        made = edited(&draft.text, &edits, draft.crlf);
    }
    let (text, undo) = match made {
        Ok(edited) => edited,
        Err(why) => return refused(why),
    };
    Plan::Ready(Box::new(Planned {
        slot,
        path,
        before: std::mem::replace(&mut draft.text, text),
        draft,
        unsaved,
        edits: edits.len(),
        why,
        undo,
    }))
}

impl Planned {
    fn row(&self, state: EditState, text: &str) -> EditedFile {
        EditedFile {
            path: self.path.clone(),
            state,
            hash: hash(text.as_bytes()),
            edits: self.edits,
            unsaved: self.unsaved,
            why: self.why.clone(),
            ..EditedFile::default()
        }
    }

    /// Writes the draft where one is kept, else the file. An app with the file open hears of it
    /// as of any change, from the watch on the files it has open.
    fn make(&self, gate: &ReadGate, saved: &mut Option<Saved>) -> Result<(), (EditState, String)> {
        let failed = |why: String| (EditState::Failed, why);
        if self.unsaved {
            return self.slot.keep(&self.draft).map_err(failed);
        }
        match (self.slot.write(gate, &self.draft, saved)).map_err(failed)? {
            Written::Saved(_) => Ok(()),
            Written::Moved => {
                let why = "it was written by something else at the same moment".to_owned();
                Err((EditState::Moved, why))
            }
        }
    }
}

/// The whole lines of `diff` that fit in `room` bytes, how many bytes they are, and what was cut.
fn within(diff: &str, room: usize) -> (String, usize) {
    if diff.len() <= room {
        return (diff.to_owned(), diff.len());
    }
    let mut used = 0_usize;
    let mut kept = String::new();
    for line in diff.split_inclusive('\n') {
        if used.saturating_add(line.len()) > room {
            break;
        }
        used = used.saturating_add(line.len());
        kept.push_str(line);
    }
    let all = diff.len();
    kept.push_str(&format!(
        "[… {used} of {all} bytes of this diff shown (PREVIEW_BYTES {PREVIEW_BYTES} over all files); preview fewer files or edits at once]\n"
    ));
    (kept, used)
}

/// Answers one `_yi/edits` ask about files under `root`.
pub fn answer(
    home: &Path,
    root: &Path,
    files: &[FileEdits],
    ask: &EditsAsk,
) -> Result<EditsResult, String> {
    answer_after(home, root, files, ask, &mut |_| ())
}

/// A test seam: [`answer`] with `held` run on each file once all are checked and before it is
/// written, the window another program has. Production calls [`answer`].
pub fn answer_after(
    home: &Path,
    root: &Path,
    files: &[FileEdits],
    ask: &EditsAsk,
    held: &mut dyn FnMut(&Path),
) -> Result<EditsResult, String> {
    answer_saving(home, root, files, ask, None, held).map(|(result, _)| result)
}

/// [`answer_after`] with each file it wrote, handed back once the lock is let go. A change asked
/// for as `what` is made whole: a file it cannot change in full stops them all.
pub fn answer_saving(
    home: &Path,
    root: &Path,
    files: &[FileEdits],
    ask: &EditsAsk,
    what: Option<&EditsKind>,
    held: &mut dyn FnMut(&Path),
) -> Result<(EditsResult, Vec<(String, Saved)>), String> {
    if files.len() > EDITS_FILES {
        return Err(format!(
            "{} files in one set, and one takes {EDITS_FILES} (EDITS_FILES); send them in two",
            files.len()
        ));
    }
    let gate = ReadGate::new(&CatastrophicContext::detect(root));
    let keep: Option<BTreeSet<&str>> = match ask {
        EditsAsk::Apply { keep } => {
            if let Some(unnamed) = files.iter().find(|file| file.hash.is_none()) {
                return Err(format!(
                    "{}: an apply names the text its edits were made on (hash)",
                    unnamed.path
                ));
            }
            (keep.as_ref()).map(|keep| keep.iter().map(String::as_str).collect())
        }
        EditsAsk::Preview => None,
    };
    // Two lists of edits for one file would each be made on text the other had not changed.
    let mut named = BTreeSet::new();
    let twice = files.iter().map(|asked| {
        let placed = placed(root, &asked.path);
        placed.is_ok_and(|(file, _)| !named.insert(file))
    });
    let twice: Vec<bool> = twice.collect();
    // A preview writes nothing, and a draft is only ever replaced whole, so it waits for nobody.
    let applies = *ask != EditsAsk::Preview;
    let folder = yi_tools::git_root(root).unwrap_or_else(|| root.to_path_buf());
    // Invariant: a merge writes this folder's files with git, which asks for no draft's lock.
    let _folder = match applies
        .then(|| hold(home, &folder, By::of(what)))
        .transpose()?
    {
        Some(Err(By::Merge)) => return Err(MERGING.to_owned()),
        Some(Err(by)) => {
            let runs = by.runs_in(&folder);
            return Err(format!(
                "{runs} Nothing was changed; try again once it is done."
            ));
        }
        held => held,
    };
    let _lock = applies.then(|| lock(home)).transpose()?;
    let mut plans: Vec<Plan> = Vec::new();
    for (asked, twice) in files.iter().zip(twice) {
        plans.push(match twice {
            true => Plan::Stopped(
                EditState::Refused,
                String::new(),
                Some("this file is named twice".to_owned()),
            ),
            false => plan(home, root, &gate, asked, keep.as_ref(), what.is_some()),
        });
    }
    let sound = plans.iter().all(|plan| matches!(plan, Plan::Ready(_)));
    let preview = *ask == EditsAsk::Preview;
    let (mut result, mut saves) = (EditsResult::default(), Vec::new());
    let (mut going, mut room) = (sound, PREVIEW_BYTES);
    for (asked, plan) in files.iter().zip(plans) {
        let plan = match plan {
            Plan::Ready(plan) => plan,
            Plan::Stopped(state, hash, why) => {
                result.files.push(EditedFile {
                    path: asked.path.clone(),
                    state,
                    hash,
                    why,
                    ..EditedFile::default()
                });
                continue;
            }
        };
        if preview {
            let mut row = plan.row(EditState::Ready, &plan.before);
            let diff = yi_tools::patch(&plan.before, &plan.draft.text, Path::new(&plan.path));
            let (diff, used) = within(diff.as_str(), room);
            (row.diff, room) = (Some(diff), room.saturating_sub(used));
            result.files.push(row);
            continue;
        }
        if !going || plan.edits == 0 {
            let mut row = plan.row(EditState::Untouched, &plan.before);
            row.why.take_if(|_| !going);
            result.files.push(row);
            continue;
        }
        held(&plan.slot.file);
        let mut saved = None;
        let made = plan.make(&gate, &mut saved);
        saves.extend(saved.map(|saved| (plan.path.clone(), saved)));
        match made {
            Ok(()) => {
                let row = plan.row(EditState::Made, &plan.draft.text);
                result.undo.push(FileEdits {
                    path: row.path.clone(),
                    hash: Some(row.hash.clone()),
                    edits: plan.undo,
                });
                result.files.push(row);
            }
            // The rest are left as they were: what stops one write mostly stops the next.
            Err((state, why)) => {
                going = false;
                let mut row = plan.row(state, &plan.before);
                row.why = Some(why);
                result.files.push(row);
            }
        }
    }
    Ok((result, saves))
}
