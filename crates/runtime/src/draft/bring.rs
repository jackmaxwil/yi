//! `_yi/bring`: main into the branch a session works on. The merge is made in git's object store
//! and settled as drafts; the session's folder is written once, by a fast-forward at the end.

use std::path::{Path, PathBuf};

use yi_types::draft::{MAX_DRAFT, StoredDraft, draft_file, hash};
use yi_types::settle::{
    Blob, BringAsk, BringFile, BringResult, Held, MergeFile, Merging, SettleAsk, SettleResult,
    Settling, Side, StoredMerge, WHOLE, Whole, flip, left, theirs_of,
};
use yi_types::text::plural;

use super::settle::{Texts, begin, remerge, stand};
use super::{Disk, Slot, disk, drafts_dir, lock};
use crate::lane::hostgit::{identity, trunk};
use crate::lane::stage::{MergedTree, merge_commits};
use crate::lane::{PLUMBING_CAP, git, git_capture, git_fed};

/// Said where a merge git cannot make is asked of an old git.
const OLD_GIT: &str = "this needs git 2.38 or newer";

fn merge_file(home: &Path, root: &Path) -> PathBuf {
    let name = hash(
        [b"merge\0", root.as_os_str().as_encoded_bytes()]
            .concat()
            .as_slice(),
    );
    drafts_dir(home).join(name).join("merge.json")
}

/// Whether a merge is being settled for the folder `root`.
pub(super) fn under_way(home: &Path, root: &Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    merge_file(home, &root).is_file()
}

fn run(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = git(root, args).map_err(|error| error.to_string())?;
    Ok(out.trim().to_owned())
}

/// A session's folder and the merge being settled for it, if one is.
struct Merge {
    home: PathBuf,
    root: PathBuf,
    at: PathBuf,
}

impl Merge {
    fn new(home: &Path, root: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        Ok(Self {
            home: home.to_path_buf(),
            at: merge_file(home, &root),
            root,
        })
    }

    fn dir(&self) -> &Path {
        self.at.parent().unwrap_or(&self.at)
    }

    fn slot(&self, path: &str) -> Slot {
        let file = self.root.join(path);
        let at = draft_file(&self.home, &file);
        Slot { at, file }
    }

    /// Incident: a pooled checkout is handed to another session, so a merge begun for a branch the
    /// folder is no longer on belongs to nobody there and is put away.
    fn load(&self) -> Result<Option<StoredMerge>, String> {
        let bytes = match std::fs::read(&self.at) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", self.at.display())),
        };
        let merge: StoredMerge = serde_json::from_slice(&bytes)
            .map_err(|error| format!("the kept merge {} is damaged: {error}", self.at.display()))?;
        if self.branch()? != merge.into {
            self.forget(&merge)?;
            return Ok(None);
        }
        Ok(Some(merge))
    }

    fn keep(&self, merge: &StoredMerge) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("the merge was not kept: {error}");
        yi_session::create_owner_only_dir(self.dir()).map_err(failed)?;
        let bytes = serde_json::to_vec(merge).map_err(|error| failed(error.into()))?;
        yi_session::replace_file(&self.at, &bytes).map_err(failed)
    }

    /// Puts away the merge and its files' drafts; the folder never held any of it.
    fn forget(&self, merge: &StoredMerge) -> Result<(), String> {
        for file in merge.files.iter().filter(|file| !file.whole) {
            self.put_away(&file.path)?;
        }
        match std::fs::remove_dir_all(self.dir()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("the merge was not put away: {error}"))
            }
            _ => Ok(()),
        }
    }

    fn put_away(&self, path: &str) -> Result<(), String> {
        let slot = self.slot(path);
        match slot.load()? {
            Some(draft) if super::merging(&draft).is_some() => slot.drop_draft(),
            _ => Ok(()),
        }
    }

    fn branch(&self) -> Result<String, String> {
        run(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])
    }

    /// A blob's text, or none for one that is no text or too long to be typed into.
    fn text(&self, blob: &Blob) -> Result<Option<Disk>, String> {
        let size = self.size(blob)?;
        if !blob.mode.starts_with("100") || size > MAX_DRAFT as u64 {
            return Ok(None);
        }
        let read = git(&self.root, &["cat-file", "blob", &blob.oid]);
        let text = read.map_err(|error| error.to_string())?;
        // git's answer is read as text with what is not replaced, which changes its length.
        let whole = text.len() as u64 == size;
        Ok(disk(text.into_bytes()).ok().filter(|_| whole))
    }

    fn size(&self, blob: &Blob) -> Result<u64, String> {
        if blob.mode == "160000" {
            return Ok(0);
        }
        let size = run(&self.root, &["cat-file", "-s", &blob.oid])?;
        size.parse()
            .map_err(|_| format!("git gave no size: {size}"))
    }

    fn time(&self, commit: &str) -> Option<u64> {
        let at = run(&self.root, &["log", "-1", "--format=%ct", commit]).ok()?;
        at.parse::<u64>().ok()?.checked_mul(1000)
    }

    /// Makes `found` the merge being settled: a draft for each clashing text, `old` ones brought
    /// up to the folder's branch as it is now with their answers kept.
    fn follow(&self, merge: &mut StoredMerge, found: MergedTree) -> Result<(), String> {
        let mut files: Vec<MergeFile> = Vec::new();
        for row in found.stages {
            if row.path.contains('\u{fffd}') {
                return Err(format!(
                    "{} is not a UTF-8 name: merge it by hand",
                    row.path
                ));
            }
            if files.last().is_none_or(|file| file.path != row.path) {
                files.push(MergeFile {
                    path: row.path,
                    ..MergeFile::default()
                });
            }
            if let Some(file) = files.last_mut() {
                match row.stage {
                    1 => file.was = Some(row.blob),
                    2 => file.yours = Some(row.blob),
                    _ => file.theirs = Some(row.blob),
                }
            }
        }
        let mut drafts = Vec::new();
        for file in &mut files {
            let old = merge.files.iter().find(|old| old.path == file.path);
            let read = |blob: &Option<Blob>| match blob {
                Some(blob) => self.text(blob),
                None => Ok(None),
            };
            let both = read(&file.yours)?.zip(read(&file.theirs)?);
            let Some((yours, theirs)) = both else {
                file.whole = true;
                if file.yours.is_none() && file.theirs.is_none() {
                    // Renamed on both sides: each new name is its own question, the old one goes.
                    file.answer = Some(Side::Yours);
                    continue;
                }
                let same =
                    old.filter(|old| (&old.yours, &old.theirs) == (&file.yours, &file.theirs));
                file.answer = same.and_then(|old| old.answer.clone());
                continue;
            };
            let slot = self.slot(&file.path);
            yi_session::create_owner_only_dir(slot.dir())
                .map_err(|error| format!("the draft was not kept: {error}"))?;
            let kept = slot.load()?;
            let ours = kept
                .as_ref()
                .is_some_and(|kept| super::merging(kept).is_some());
            if kept.is_some() && !ours {
                return Err(format!(
                    "You have unsaved words in {}. Save them or drop them first.",
                    file.path
                ));
            }
            let was = read(&file.was)?;
            let begun = kept.and_then(|kept| kept.settling);
            let same = old.is_some_and(|old| old.yours == file.yours);
            let settling = match begun {
                Some(settling) if same => settling,
                Some(settling) => rebased(slot.dir(), settling, was, yours)?,
                None => {
                    let crlf = match &was {
                        Some(was) if was.crlf == yours.crlf => theirs.crlf,
                        _ => yours.crlf,
                    };
                    let texts = Texts {
                        mine: (yours.text, yours.crlf),
                        was: was.map(|was| (was.text, was.crlf)),
                        theirs: (theirs.text, theirs.crlf),
                    };
                    Settling {
                        yours_at: self.time(&merge.ours),
                        merging: Some(Merging {
                            from: merge.from.clone(),
                            crlf,
                            at: self.time(&merge.theirs),
                        }),
                        // No file's hash, so nothing but the end of the merge writes this text.
                        base: Some(format!("merge:{}", merge.theirs)),
                        ..begin(slot.dir(), texts)?
                    }
                }
            };
            let mut draft = StoredDraft {
                file: slot.file.to_string_lossy().into_owned(),
                settling: Some(settling),
                ..StoredDraft::default()
            };
            stand(&mut draft, None)?;
            drafts.push((slot, draft));
        }
        let gone = |old: &&MergeFile| !files.iter().any(|file| file.path == old.path);
        for old in merge.files.iter().filter(gone) {
            self.put_away(&old.path)?;
        }
        (merge.files, merge.tree) = (files, found.tree);
        self.keep(merge)?;
        for (slot, draft) in drafts {
            slot.keep(&draft)?;
        }
        Ok(())
    }

    /// Brings the merge up to the folder's branch; true when a commit was made there since.
    fn refresh(&self, merge: &mut StoredMerge) -> Result<bool, String> {
        let head = run(&self.root, &["rev-parse", "HEAD"])?;
        let missing = merge
            .files
            .iter()
            .any(|file| !file.whole && !self.slot(&file.path).at.is_file());
        let moved = head != merge.ours;
        if moved || missing {
            merge.ours = head;
            let found = merge_commits(&self.root, &merge.ours, &merge.theirs);
            self.follow(merge, found.map_err(|error| error.to_string())?)?;
        }
        Ok(moved)
    }

    /// What a merge would bring where, or why none can be begun.
    fn plan(&self) -> Result<StoredMerge, Box<BringResult>> {
        let from = trunk(&self.root).to_string();
        let into = self.branch().unwrap_or_default();
        let refuse = |uncommitted: bool, why: String| {
            Box::new(BringResult {
                from: from.clone(),
                into: into.clone(),
                project: !into.starts_with("yi/"),
                refused: Some(why),
                uncommitted,
                ..BringResult::default()
            })
        };
        let refused = |why: String| refuse(false, why);
        if into.is_empty() || into == "HEAD" {
            return Err(refused(format!(
                "This folder is on no git branch, so there is nothing to bring {from} into."
            )));
        }
        if into == from {
            return Err(refused(format!(
                "This chat works on {from} itself, in the project folder. Start a chat in its own copy to keep its work apart."
            )));
        }
        // Drafts stay under the session's folder, and a merge changes files outside a part of it.
        let inside = run(&self.root, &["rev-parse", "--show-prefix"]).map_err(refused)?;
        if !inside.is_empty() {
            return Err(refused(format!(
                "This chat works in {inside}, a part of the project. Start a chat in the whole project to bring {from} in."
            )));
        }
        let status = ["status", "--porcelain", "--untracked-files=no"];
        if !run(&self.root, &status).map_err(refused)?.is_empty() {
            let why =
                "This chat has changes that are not committed yet. Commit them first.".to_owned();
            return Err(refuse(true, why));
        }
        let ours = run(&self.root, &["rev-parse", "HEAD"]).map_err(refused)?;
        let theirs = ["rev-parse", &format!("refs/heads/{from}")];
        let theirs = run(&self.root, &theirs).map_err(refused)?;
        let range = format!("{ours}..{theirs}");
        let behind = run(&self.root, &["rev-list", "--count", &range]).map_err(refused)?;
        if behind == "0" {
            return Err(refused(format!(
                "This chat already has everything in {from}."
            )));
        }
        Ok(StoredMerge {
            root: self.root.to_string_lossy().into_owned(),
            from,
            into,
            ours,
            theirs,
            ..StoredMerge::default()
        })
    }

    fn standing(&self, merge: &StoredMerge) -> Result<BringResult, String> {
        let mut files = Vec::new();
        let asked = |file: &&MergeFile| file.yours.is_some() || file.theirs.is_some();
        for file in merge.files.iter().filter(asked) {
            let left = if file.whole {
                usize::from(file.answer.is_none())
            } else {
                let draft = self.slot(&file.path).load()?;
                let settling = draft.and_then(|draft| draft.settling);
                settling.map_or(1, |settling| left(&settling.pieces))
            };
            files.push(BringFile {
                path: file.path.clone(),
                left,
            });
        }
        Ok(BringResult {
            from: merge.from.clone(),
            into: merge.into.clone(),
            active: true,
            files,
            project: !merge.into.starts_with("yi/"),
            ..BringResult::default()
        })
    }

    /// The settled file as a blob of the repository, or none for one that goes.
    fn settled(&self, file: &MergeFile) -> Result<Option<Blob>, String> {
        if file.whole {
            return Ok(match file.answer {
                Some(Side::Theirs) => file.theirs.clone(),
                _ => file.yours.clone(),
            });
        }
        let draft = self.slot(&file.path).load()?;
        let settling = draft.as_ref().and_then(|draft| draft.settling.as_ref());
        let crlf = settling.and_then(|s| Some(s.merging.as_ref()?.crlf));
        let draft = draft.as_ref().zip(crlf);
        let (draft, crlf) = draft.ok_or_else(|| format!("{} lost its draft", file.path))?;
        let ended = match crlf {
            true => draft.text.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => draft.text.clone(),
        };
        let written = git_fed(&self.root, &["hash-object", "-w", "--stdin"], &ended, None);
        let oid = written
            .map_err(|error| error.to_string())?
            .trim()
            .to_owned();
        // A mode one side changed is the merged one.
        let mode = |blob: &Option<Blob>| blob.as_ref().map(|blob| blob.mode.clone());
        let (was, yours, theirs) = (mode(&file.was), mode(&file.yours), mode(&file.theirs));
        let mode = if yours == was { theirs } else { yours };
        let mode = mode.unwrap_or_else(|| "100644".to_owned());
        Ok(Some(Blob { mode, oid }))
    }

    /// Commits the merge and moves the folder's branch to it, all or nothing.
    fn finish(&self, merge: &StoredMerge) -> Result<(), String> {
        let index = self.dir().join("index");
        let _stale = std::fs::remove_file(&index);
        let index = index.to_string_lossy().into_owned();
        let staged = |args: &[&str]| {
            let env = [("GIT_INDEX_FILE", index.as_str())];
            git_capture(&self.root, args, &env, None, PLUMBING_CAP)
                .map(|out| out.stdout.trim().to_owned())
                .map_err(|error| error.to_string())
        };
        staged(&["read-tree", &merge.tree])?;
        for file in &merge.files {
            match self.settled(file)? {
                Some(Blob { mode, oid }) => {
                    let entry = format!("{mode},{oid},{}", file.path);
                    staged(&["update-index", "--add", "--cacheinfo", &entry])?
                }
                None => staged(&["update-index", "--force-remove", "--", &file.path])?,
            };
        }
        let tree = staged(&["write-tree"])?;
        let message = format!("Merge branch '{}' into {}", merge.from, merge.into);
        let commit = [
            "commit-tree",
            &tree,
            "-p",
            &merge.ours,
            "-p",
            &merge.theirs,
            "-m",
            &message,
        ];
        let commit = run(&self.root, &[&identity(&self.root)[..], &commit].concat())?;
        run(&self.root, &["merge", "--ff-only", "--no-edit", &commit])?;
        Ok(())
    }
}

/// `settling` with the folder's own text moved to `yours`: the same merge seen from its other side.
fn rebased(
    dir: &Path,
    mut settling: Settling,
    was: Option<Disk>,
    yours: Disk,
) -> Result<Settling, String> {
    let ended = |disk: Disk, raw: bool| match raw && disk.crlf {
        true => disk.text.replace('\n', "\r\n"),
        false => disk.text,
    };
    let raw = settling.mine.contains("\r\n");
    let yours = ended(yours, raw);
    flip(&mut settling.pieces);
    settling.pieces = remerge(dir, &settling.pieces, &yours)?;
    flip(&mut settling.pieces);
    settling.mine = yours;
    settling.was = was.map_or_else(String::new, |was| ended(was, raw));
    Ok(settling)
}

/// Throws away every answer given for one file of a merge.
pub(super) fn again(dir: &Path, settling: &mut Settling) -> Result<(), String> {
    let theirs = theirs_of(&settling.pieces);
    let texts = Texts {
        mine: (settling.mine.clone(), false),
        was: (!settling.unknown).then(|| (settling.was.clone(), false)),
        theirs: (theirs, false),
    };
    settling.pieces = begin(dir, texts)?.pieces;
    Ok(())
}

/// The answer for a file of a merge that is settled whole; none for any other file.
pub(super) fn whole(
    home: &Path,
    root: &Path,
    path: &str,
    ask: &SettleAsk,
) -> Result<Option<SettleResult>, String> {
    let at = Merge::new(home, root)?;
    if !at.at.is_file() {
        return Ok(None);
    }
    let Some(mut merge) = at.load()? else {
        return Ok(None);
    };
    let (from, times) = (merge.from.clone(), [&merge.ours, &merge.theirs]);
    let [yours_at, theirs_at] = times.map(|commit| at.time(commit));
    let files = merge.files.iter_mut();
    let Some(file) = files.into_iter().find(|f| f.whole && f.path == path) else {
        return Ok(None);
    };
    let mut stale = false;
    let answer = match ask {
        SettleAsk::Start { again: false } => file.answer.clone(),
        SettleAsk::Start { again: true } => None,
        SettleAsk::Pick { id, side, .. } => {
            stale = id != WHOLE || matches!(side, Some(Side::Both | Side::Own | Side::Other(_)));
            if stale {
                file.answer.clone()
            } else {
                side.clone()
            }
        }
    };
    let moved = file.answer != answer;
    file.answer = answer.clone();
    let held = |blob: &Option<Blob>| -> Result<Held, String> {
        let Some(blob) = blob else {
            return Ok(Held::default());
        };
        Ok(Held {
            bytes: Some(at.size(blob)?),
            text: at.text(blob)?.map(|disk| disk.text),
        })
    };
    let whole = Whole {
        yours: held(&file.yours)?,
        theirs: held(&file.theirs)?,
        answer,
    };
    if moved {
        at.keep(&merge)?;
    }
    Ok(Some(SettleResult {
        path: path.to_owned(),
        whole: Some(whole),
        stale,
        merging: Some(from),
        yours_at,
        theirs_at,
        ..SettleResult::default()
    }))
}

/// Answers one `_yi/bring` ask for the folder `root`.
pub fn bring(home: &Path, root: &Path, ask: BringAsk) -> Result<BringResult, String> {
    let _lock = lock(home)?;
    let at = Merge::new(home, root)?;
    // A folder git does not know has no merge; what is said of it is the plan's to say.
    let begun = match at.at.is_file() {
        true => at.load()?,
        false => None,
    };
    let Some(mut merge) = begun else {
        let mut merge = match at.plan() {
            Ok(merge) => merge,
            Err(refused) => return Ok(*refused),
        };
        let mut told = BringResult {
            project: !merge.into.starts_with("yi/"),
            from: merge.from.clone(),
            into: merge.into.clone(),
            ..BringResult::default()
        };
        if ask != BringAsk::Start {
            return Ok(told);
        }
        let found = match merge_commits(&at.root, &merge.ours, &merge.theirs) {
            Ok(found) => found,
            Err(error) => {
                let old = error.to_string().contains("usage: git merge-tree");
                told.refused = Some(if old {
                    OLD_GIT.to_owned()
                } else {
                    error.to_string()
                });
                return Ok(told);
            }
        };
        if let Err(why) = at.follow(&mut merge, found) {
            at.forget(&merge)?;
            told.refused = Some(why);
            return Ok(told);
        }
        return at.standing(&merge);
    };
    let (from, into) = (merge.from.clone(), merge.into.clone());
    let mut said = None;
    match ask {
        BringAsk::Look => {}
        BringAsk::Start => _ = at.refresh(&mut merge)?,
        BringAsk::Abandon => {
            at.forget(&merge)?;
            return Ok(BringResult {
                project: !into.starts_with("yi/"),
                said: Some("Stopped. This chat's copy is as it was before.".to_owned()),
                from,
                into,
                ..BringResult::default()
            });
        }
        BringAsk::Finish => {
            let moved = at.refresh(&mut merge)?;
            let standing = at.standing(&merge)?;
            let open = standing.files.iter().filter(|file| file.left > 0).count();
            if open > 0 {
                let files = plural(open, "file");
                said = Some(format!(
                    "{open} {files} still to settle before {from} comes in."
                ));
            } else if moved {
                let why = "This chat got a new commit meanwhile. Look once more, then finish.";
                said = Some(why.to_owned());
            } else if let Err(why) = at.finish(&merge) {
                said = Some(format!("Nothing was changed: {why}"));
            } else {
                at.forget(&merge)?;
                let settled = merge.files.len();
                return Ok(BringResult {
                    project: standing.project,
                    said: Some(match settled {
                        0 => format!("{from} is in this chat now."),
                        n => format!(
                            "{from} is in this chat now, {n} {} settled.",
                            plural(n, "file")
                        ),
                    }),
                    from,
                    into,
                    ..BringResult::default()
                });
            }
        }
    }
    Ok(BringResult {
        said,
        ..at.standing(&merge)?
    })
}
