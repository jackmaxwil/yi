//! `_yi/bring`: main into the branch a session works on. The merge is made in git's object store
//! and settled as drafts; the session's folder is written once, by a fast-forward at the end.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use yi_permission::{CatastrophicContext, ReadGate};
use yi_types::draft::{MAX_DRAFT, StoredDraft, draft_file, hash};
use yi_types::settle::{
    Blob, BringAsk, BringFile, BringResult, Held, MergeFile, Merging, SettleAsk, SettleResult,
    Settling, Side, StoredMerge, WHOLE, Whole, flip, left, theirs_of,
};
use yi_types::text::plural;

use super::settle::{Texts, begin, remerge, stand};
use super::{Disk, Found, Slot, disk, drafts_dir, lock, look};
use crate::lane::hostgit::{git_capped, git_writes, identity, trunk};
use crate::lane::stage::{MergedTree, merge_commits};
use crate::lane::{PLUMBING_CAP, git, git_capture, git_fed};

/// Said where a merge git cannot make is asked of an old git.
const OLD_GIT: &str = "this needs git 2.38 or newer";

/// A side's commit has 41 bytes a file here, so this is 1.6 million files.
const TREE_CAP: usize = 64 << 20;

/// How often a merge is made again because somebody typed into it meanwhile.
const TRIES: usize = 5;

fn merge_file(home: &Path, root: &Path) -> PathBuf {
    let name = [b"merge\0", root.as_os_str().as_encoded_bytes()].concat();
    drafts_dir(home).join(hash(&name)).join("merge.json")
}

/// The file on both sides of a clash that git gave another name, since the other side has a folder
/// or a file of another kind there: `a~<commit>`.
fn renamed_aside<'a>(path: &'a str, merge: &StoredMerge) -> Option<&'a str> {
    let sides = [&merge.ours, &merge.theirs].into_iter();
    let mut names = sides.filter_map(|side| path.split_once(&format!("~{side}")));
    names.next().map(|(name, _)| name)
}

/// The first line of `text` that is one of git's marks and is in none of `sides`.
fn mark<'a>(text: &'a str, sides: &[&str]) -> Option<(usize, &'a str)> {
    // Seven or more of one of these and a space: git adds one for a merge inside a merge.
    let is_mark = |line: &str| {
        let run = |mark: char| line.trim_start_matches(mark);
        let long = |rest: &str| line.len().saturating_sub(rest.len()) >= 7;
        let mut rests = ['<', '|', '>'].map(run).into_iter();
        rests.any(|rest| long(rest) && rest.starts_with(' '))
    };
    let had: HashSet<&str> = sides.iter().flat_map(|side| side.lines()).collect();
    let mut lines = text.lines().enumerate();
    lines.find(|(_, line)| is_mark(line) && !had.contains(line))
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

    /// One start, finish or stop of this folder's merge at a time. The drafts have their own lock,
    /// held only to write, so no key typed in any file waits for git.
    fn alone(&self) -> Result<File, String> {
        let name = self.dir().file_name().unwrap_or_default();
        let at = drafts_dir(&self.home).with_file_name("merges").join(name);
        yi_session::lock_file(&at.with_extension("lock"))
            .map_err(|error| format!("the merge is not reachable: {error}"))
    }

    fn read(&self) -> Result<Option<StoredMerge>, String> {
        let bytes = match std::fs::read(&self.at) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", self.at.display())),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("the kept merge {} is damaged: {error}", self.at.display()))
    }

    /// Incident: a pooled checkout is handed to another session, so a merge begun for a branch the
    /// folder is no longer on belongs to nobody there. On no branch a rebase runs, and it is kept.
    fn load(&self) -> Result<Option<StoredMerge>, String> {
        let Some(merge) = self.read()? else {
            return Ok(None);
        };
        let on = self.branch()?;
        if on == merge.into || on == "HEAD" {
            return Ok(Some(merge));
        }
        let _lock = lock(&self.home)?;
        let now = self.read()?.filter(|now| now.into == on);
        if now.is_none() {
            self.forget(&merge)?;
        }
        Ok(now)
    }

    fn keep(&self, merge: &StoredMerge) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("the merge was not kept: {error}");
        yi_session::create_owner_only_dir(self.dir()).map_err(failed)?;
        let bytes = serde_json::to_vec(merge).map_err(|error| failed(error.into()))?;
        yi_session::replace_file(&self.at, &bytes).map_err(failed)
    }

    /// Puts away the merge and its files' drafts, under the drafts' lock.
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
        let failed = |error: crate::lane::LaneError| error.to_string();
        let text = git(&self.root, &["cat-file", "blob", &blob.oid]).map_err(failed)?;
        // What is no text was read as U+FFFD, which can be as long as what it stands for.
        if text.contains('\u{fffd}') {
            let same = git_fed(&self.root, &["hash-object", "--stdin"], &text, None);
            if same.map_err(failed)?.trim() != blob.oid {
                return Ok(None);
            }
        }
        Ok(disk(text.into_bytes()).ok())
    }

    /// Every blob in a commit's tree.
    fn blobs(&self, commit: &str) -> Result<HashSet<String>, String> {
        let args = ["ls-tree", "-r", "-z", "--format=%(objectname)", commit];
        let listed = git_capped(&self.root, &args, None, TREE_CAP);
        let listed = listed.map_err(|error| error.to_string())?;
        Ok(listed.split('\0').map(str::to_owned).collect())
    }

    /// Why git's answer cannot be settled here. Incident: a file renamed on both sides came with
    /// git's marks already in both its texts, and they were committed as the person's answer.
    fn unsettled(&self, merge: &StoredMerge, found: &MergedTree) -> Result<Option<String>, String> {
        let from = &merge.from;
        let by_hand = format!("Merge {from} in with git, or ask Yi to.");
        let sides = match found.stages.is_empty() {
            true => return Ok(None),
            false => [self.blobs(&merge.ours)?, self.blobs(&merge.theirs)?],
        };
        for row in &found.stages {
            let path = &row.path;
            if path.contains('\u{fffd}') {
                return Ok(Some(format!("{path} is not a UTF-8 name. {by_hand}")));
            }
            if let Some(name) = renamed_aside(path, merge) {
                return Ok(Some(format!(
                    "{name} is a file on one side and something else, such as a folder, on the other. {by_hand}"
                )));
            }
            let side = match row.stage {
                2 => sides.first(),
                3 => sides.last(),
                _ => None,
            };
            if side.is_some_and(|side| !side.contains(&row.blob.oid)) {
                return Ok(Some(format!(
                    "{path} was renamed while both sides changed it, which cannot be settled here. {by_hand}"
                )));
            }
        }
        Ok(None)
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
        let at = run(
            &self.root,
            &["log", "-1", "--no-show-signature", "--format=%ct", commit],
        )
        .ok()?;
        at.parse::<u64>().ok()?.checked_mul(1000)
    }

    /// Makes `found` the merge being settled: a draft for each clashing text, earlier answers kept.
    /// Git's work is done first; what was typed or answered meanwhile makes it start again.
    fn follow(&self, merge: &mut StoredMerge, found: MergedTree) -> Result<(), String> {
        if let Some(why) = self.unsettled(merge, &found)? {
            return Err(why);
        }
        for _ in 0..TRIES {
            let was = self.read()?;
            if let Some(was) = &was {
                merge.files.clone_from(&was.files);
            }
            let (files, drafts) = self.drafted(merge, &found)?;
            let _lock = lock(&self.home)?;
            let mut same = self.read()? == was;
            for (slot, began, _) in &drafts {
                same = same && slot.load()? == *began;
            }
            if !same {
                continue;
            }
            let gone = |old: &&MergeFile| !files.iter().any(|file| file.path == old.path);
            for old in merge.files.iter().filter(gone) {
                self.put_away(&old.path)?;
            }
            merge.files = files;
            merge.tree.clone_from(&found.tree);
            self.keep(merge)?;
            for (slot, _, draft) in drafts {
                slot.keep(&draft)?;
            }
            return Ok(());
        }
        Err("Somebody is typing in these files. Try again in a moment.".to_owned())
    }

    /// The files of a merge git made, and the draft of each that is settled by line beside the one
    /// it was made from.
    fn drafted(&self, merge: &StoredMerge, found: &MergedTree) -> Result<Drafted, String> {
        let mut files: Vec<MergeFile> = Vec::new();
        for row in found.stages.clone() {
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
            yi_session::create_owner_only_dir(self.dir())
                .map_err(|error| format!("the merge was not kept: {error}"))?;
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
            let begun = kept.clone().and_then(|kept| kept.settling);
            let same = old.is_some_and(|old| old.yours == file.yours);
            let settling = match begun {
                Some(settling) if same => settling,
                Some(settling) => rebased(self.dir(), settling, was, yours)?,
                None => {
                    // A text with no line end says nothing of how the file's lines end.
                    let ends = |disk: &Disk| disk.text.contains('\n').then_some(disk.crlf);
                    let (began, ours) = (was.as_ref().and_then(ends), ends(&yours));
                    let crlf = match began == ours {
                        true => ends(&theirs).or(ours),
                        false => ours.or(ends(&theirs)).or(began),
                    };
                    let crlf = crlf.unwrap_or(false);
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
                        ..begin(self.dir(), texts)?
                    }
                }
            };
            let mut draft = StoredDraft {
                file: slot.file.to_string_lossy().into_owned(),
                settling: Some(settling),
                ..StoredDraft::default()
            };
            stand(&mut draft, None)?;
            drafts.push((slot, kept, draft));
        }
        Ok((files, drafts))
    }

    /// Brings the merge up to the folder's branch; true when a commit was made there since.
    fn refresh(&self, merge: &mut StoredMerge) -> Result<bool, String> {
        if self.branch()? != merge.into {
            return Err(format!(
                "This folder is on no branch just now, as while a rebase runs. Your answers are kept: try again once it is back on {}.",
                merge.into
            ));
        }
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
            from,
            into,
            ours,
            theirs,
            ..StoredMerge::default()
        })
    }

    fn standing(&self, merge: &StoredMerge) -> Result<BringResult, String> {
        let _lock = lock(&self.home)?;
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
        let read = |blob: &Option<Blob>| match blob {
            Some(blob) => self.text(blob),
            None => Ok(None),
        };
        let had = [read(&file.was)?, read(&file.yours)?, read(&file.theirs)?];
        let had: Vec<&str> = had.iter().flatten().map(|disk| &*disk.text).collect();
        if let Some((at, line)) = mark(&draft.text, &had) {
            return Err(format!(
                "{} holds one of git's marks that neither side had, on line {}: {line}. Take it out first.",
                file.path,
                at.saturating_add(1)
            ));
        }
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

    /// The settled merge as a commit nothing points to yet.
    fn commit(&self, merge: &StoredMerge) -> Result<String, String> {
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
        run(&self.root, &[&identity(&self.root)[..], &commit].concat())
    }

    /// Commits the merge and moves the folder's branch to it.
    fn finish(&self, merge: &mut StoredMerge) -> Result<(), String> {
        let nothing = |why: String| format!("Nothing was changed: {why}");
        let commit = self.commit(merge).map_err(nothing)?;
        // Kept first, so a merge that ends as the folder is written is known for what it made.
        merge.made = Some(commit.clone());
        {
            let _lock = lock(&self.home).map_err(nothing)?;
            self.keep(merge).map_err(nothing)?;
        }
        let only = ["merge", "--ff-only", "--no-squash", "--no-autostash"];
        git_writes(&self.root, &[&only[..], &[&commit]].concat())
    }

    /// Puts away a merge the folder's branch has. Words typed since its commit was made are in
    /// nobody's file yet, so they stay as unsaved words of that file.
    fn close(&self, merge: &StoredMerge) -> Result<(), String> {
        let gate = ReadGate::new(&CatastrophicContext::detect(&self.root));
        let mut committed = Vec::new();
        for file in merge.files.iter().filter(|file| !file.whole) {
            let Some(made) = &merge.made else { continue };
            let blob = Blob {
                oid: run(&self.root, &["rev-parse", &format!("{made}:{}", file.path)])?,
                mode: "100644".to_owned(),
            };
            if let Some(made) = self.text(&blob)? {
                committed.push((self.slot(&file.path), made));
            }
        }
        let _lock = lock(&self.home)?;
        for (slot, made) in committed {
            let Some(mut draft) = slot.load()? else {
                continue;
            };
            if super::merging(&draft).is_none() || draft.text == made.text {
                continue;
            }
            // The folder's own bytes may be what a filter of git's made of the commit's.
            let there = match look(&gate, &slot.file) {
                Ok(Found::Text(there)) if there.text == made.text => there,
                _ => made,
            };
            (draft.settling, draft.crlf) = (None, there.crlf);
            (draft.base, draft.was) = (Some(there.hash), there.text);
            slot.keep(&draft)?;
        }
        self.forget(merge)
    }

    /// Whether the folder's branch has all that is being brought in.
    fn has(&self, merge: &StoredMerge) -> bool {
        let args = ["merge-base", "--is-ancestor", &merge.theirs, "HEAD"];
        let on = self.branch().is_ok_and(|on| on == merge.into);
        on && run(&self.root, &args).is_ok()
    }
}

type Drafted = (
    Vec<MergeFile>,
    Vec<(Slot, Option<StoredDraft>, StoredDraft)>,
);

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
    let began = merge.clone();
    let (from, times) = (merge.from.clone(), [&merge.ours, &merge.theirs]);
    let [yours_at, theirs_at] = times.map(|commit| at.time(commit));
    let path = Path::new(path);
    let inside = [root, &at.root].map(|root| path.strip_prefix(root).ok());
    let path = inside.into_iter().flatten().next().unwrap_or(path);
    let files = merge.files.iter_mut();
    let Some(file) = files
        .into_iter()
        .find(|f| f.whole && Path::new(&f.path) == path)
    else {
        return Ok(None);
    };
    let path = file.path.clone();
    let mut stale = false;
    let answer = match ask {
        SettleAsk::Start { again: false } => file.answer.clone(),
        SettleAsk::Start { again: true } => None,
        SettleAsk::Pick { id, side, .. } => {
            stale = id != WHOLE || !matches!(side, Side::Yours | Side::Theirs);
            if stale {
                file.answer.clone()
            } else {
                Some(side.clone())
            }
        }
    };
    let moved = file.answer != answer;
    file.answer = answer.clone();
    let held = |blob: &Option<Blob>| -> Result<Held, String> {
        let Some(blob) = blob else {
            return Ok(Held::default());
        };
        let text = match blob.mode.as_str() {
            "120000" => Some(run(&at.root, &["cat-file", "blob", &blob.oid])?),
            _ => at.text(blob)?.map(|disk| disk.text),
        };
        Ok(Held {
            bytes: Some(at.size(blob)?),
            text,
        })
    };
    let whole = Whole {
        yours: held(&file.yours)?,
        theirs: held(&file.theirs)?,
        answer,
    };
    if moved {
        let _lock = lock(home)?;
        if at.read()?.as_ref() != Some(&began) {
            return Err("The merge moved on meanwhile. Look once more, then answer.".to_owned());
        }
        at.keep(&merge)?;
    }
    Ok(Some(SettleResult {
        path,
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
    let at = Merge::new(home, root)?;
    let _alone = match ask {
        BringAsk::Look => None,
        _ => Some(at.alone()?),
    };
    let Some(mut merge) = at.load()? else {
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
            let _lock = lock(home)?;
            at.forget(&merge)?;
            told.refused = Some(why);
            return Ok(told);
        }
        return at.standing(&merge);
    };
    let (from, into) = (merge.from.clone(), merge.into.clone());
    let gone = |said: String| BringResult {
        project: !into.starts_with("yi/"),
        said: Some(said),
        from: from.clone(),
        into: into.clone(),
        ..BringResult::default()
    };
    let mut said = None;
    match ask {
        BringAsk::Look => {}
        BringAsk::Abandon => {
            let _lock = lock(home)?;
            at.forget(&merge)?;
            let said = "Stopped. This chat's copy is as it was before.";
            return Ok(gone(said.to_owned()));
        }
        // The app or the machine went as the last finish wrote the folder, or main came in by hand.
        BringAsk::Start | BringAsk::Finish if at.has(&merge) => {
            at.close(&merge)?;
            return Ok(gone(format!("{from} is in this chat now.")));
        }
        BringAsk::Start => _ = at.refresh(&mut merge)?,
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
            } else if let Err(why) = at.finish(&mut merge) {
                said = Some(why);
            } else {
                at.close(&merge)?;
                return Ok(gone(match merge.files.len() {
                    0 => format!("{from} is in this chat now."),
                    n => format!(
                        "{from} is in this chat now, {n} {} settled.",
                        plural(n, "file")
                    ),
                }));
            }
        }
    }
    Ok(BringResult {
        said,
        ..at.standing(&merge)?
    })
}
