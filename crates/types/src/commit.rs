//! A person's commit of chosen pieces: what is uncommitted (`_yi/changes`), the commit
//! (`_yi/commit`), the push (`_yi/push`), and the ticks every app keeps between them.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The uncommitted work in a session's folder against its last commit, as files and pieces.
pub const CHANGES_METHOD: &str = "_yi/changes";
/// Commits the chosen pieces and nothing else, hooks and signing included.
pub const COMMIT_METHOD: &str = "_yi/commit";
/// Drafts a message for the chosen pieces; nothing is committed.
pub const COMMIT_MESSAGE_METHOD: &str = "_yi/commit_message";
/// Stops the commit or push running in the session's folder; the result is empty.
pub const COMMIT_STOP_METHOD: &str = "_yi/commit_stop";
/// Pushes the branch to the branch of its own name; it never forces.
pub const PUSH_METHOD: &str = "_yi/push";
/// The `sessionUpdate` telling a session's clients how its running commit or push stands.
pub const COMMIT_CHANGED: &str = "_yi/commit_changed";

/// `_yi/changes` params: `seen` is the `id` of the answer the client shows, so an unchanged
/// folder is answered without its patches.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/changes` result. `same` says nothing moved since `seen`, and the rest is then left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesResult {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same: bool,
    #[serde(default)]
    pub files: Vec<ChangedFile>,
    /// The branch a commit lands on; absent when the folder is on no branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The last commit's short hash; absent before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Where a push would go; absent with no branch or no remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushTo>,
    /// Why nothing can be committed now, such as a merge in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// What holds of the whole list, such as that it covers more than the chat's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The `[…]` row of a list past its cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    /// The commit or push running in this folder now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<CommitRun>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where `_yi/push` sends the branch: `new` when the remote has no such branch yet, `main` when it
/// is the branch the project lands on, or may be, which asks a second time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushTo {
    /// A remote's name, or the address itself when the branch is set to push to one.
    pub remote: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub main: bool,
    /// Commits the remote's branch lacks, as last fetched.
    #[serde(default)]
    pub ahead: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a press of push does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushStep {
    /// Asks a second time, by [`PushTo::question`].
    Ask,
    Push,
    /// Commits what is ticked first.
    Commit,
}

impl PushTo {
    /// "origin/work", or for an address "work at https://…".
    pub fn name(&self) -> String {
        match self.remote.contains(':') || self.remote.starts_with(['/', '.', '~']) {
            true => format!("{} at {}", self.branch, self.remote),
            false => format!("{}/{}", self.remote, self.branch),
        }
    }

    /// The question before a push that the project's work may land by.
    pub fn question(&self) -> String {
        let lands = match self.branch.as_str() {
            "main" | "master" => "lands",
            _ => "may land",
        };
        format!("Push to {}? The project's work {lands} there.", self.name())
    }

    /// `sure` once the question was answered; `owed` when the commit is made and only its push
    /// waits. What was left out of the last commit does not hold that commit back.
    pub fn step(&self, sure: bool, owed: bool, picked: usize) -> PushStep {
        match (sure, owed || (self.ahead > 0 && picked == 0)) {
            (false, _) if self.main => PushStep::Ask,
            (_, true) => PushStep::Push,
            (_, false) => PushStep::Commit,
        }
    }
}

impl ChangesResult {
    /// The branch a commit lands on, where a push of it goes and what waits to be pushed.
    pub fn place(&self) -> String {
        let on = match &self.branch {
            Some(branch) => format!("On {branch}"),
            None => {
                return "On no branch: a commit is kept, but there is nowhere to push it"
                    .to_owned();
            }
        };
        let Some(push) = &self.push else { return on };
        let new = if push.new { ", a new branch there" } else { "" };
        let ahead = match push.ahead {
            0 => String::new(),
            1 => " · 1 commit not pushed".to_owned(),
            many => format!(" · {many} commits not pushed"),
        };
        // A branch pushed under its own name is not named twice.
        let to = match self.branch.as_ref() == Some(&push.branch) {
            true => push.remote.clone(),
            false => push.name(),
        };
        format!("{on} · pushes to {to}{new}{ahead}")
    }
}

/// One file with uncommitted work.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    /// The name a renamed file had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub state: FileState,
    /// Moves whenever anything of the file's change does.
    pub id: String,
    #[serde(default)]
    pub added: u64,
    #[serde(default)]
    pub removed: u64,
    /// The file's patch as git writes it, names unquoted; empty when `note` says why.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch: String,
    /// The id of each hunk of `patch`, in its order; empty when the file is one whole piece.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<String>,
    /// What a person is told in place of the patch, or beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The file cannot be committed from here, as `note` says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed: bool,
    /// Yi's running turn wrote this file last.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editing: bool,
    /// The person has unsaved words in it; a commit takes the saved text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsaved: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileState {
    New,
    #[default]
    Modified,
    Deleted,
    Renamed,
    #[serde(untagged)]
    Other(String),
}

impl ChangedFile {
    /// The pieces a person can tick in this file.
    pub fn pieces(&self) -> usize {
        self.hunks.len().max(1)
    }

    /// The words after its name: "new file", or none for an ordinary edit.
    pub fn label(&self) -> &'static str {
        match self.state {
            FileState::New => "new file",
            FileState::Deleted => "deleted",
            FileState::Renamed => "renamed",
            FileState::Modified | FileState::Other(_) => "",
        }
    }

    /// Each hunk of `patch`, its `@@` line first; one for a file that is one piece with a patch.
    pub fn hunk_patches(&self) -> Vec<&str> {
        let starts = self
            .patch
            .match_indices("\n@@ ")
            .map(|(at, _)| at.saturating_add(1));
        let starts: Vec<usize> = starts.collect();
        let ends = starts.iter().skip(1).copied().chain([self.patch.len()]);
        let hunk = |(start, end): (&usize, usize)| self.patch.get(*start..end);
        starts.iter().zip(ends).filter_map(hunk).collect()
    }

    /// The first changed line of each hunk, by the file as it is now.
    pub fn lines(&self) -> Vec<u64> {
        let mut lines = Vec::new();
        let (mut at, mut found) = (0_u64, true);
        for line in self.patch.lines() {
            if let Some(start) = line.strip_prefix("@@ ").and_then(new_start) {
                if !found {
                    lines.push(at);
                }
                (at, found) = (start, false);
            } else if !found && line.starts_with(['+', '-']) {
                lines.push(at);
                found = true;
            } else if !found {
                at = at.saturating_add(1);
            }
        }
        lines
    }
}

/// `-20,3 +21,4 @@` starts at 21 in the file as it is now.
fn new_start(header: &str) -> Option<u64> {
    let new = header.split_once('+')?.1;
    let end = new.find([',', ' '])?;
    new.get(..end)?.parse().ok()
}

/// `_yi/commit` params.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitParams {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub pieces: Vec<CommitPiece>,
    /// The branch the app shows; the commit is refused once the folder is on another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What of one file a commit takes: the hunks named, or with none the whole file as `id` showed
/// it. A piece that moved since is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitPiece {
    pub path: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<String>,
}

/// `_yi/commit` and `_yi/push` result: the commit made (`sha`) or the branch pushed (`pushed`),
/// or why not (`refused`), beside what git and its hooks printed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    /// `origin/<branch>`, once it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The branch to name in `confirm` before a push to it is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// What else happened, good or bad, that a person must know: the commit or push stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/push` params: `confirm` names the main branch when the push goes to it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// The branch the app shows; the push is refused once the folder is on another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A commit or push on its way, or just over (`running` false), with what it printed so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRun {
    pub doing: Doing,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub output: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    #[default]
    Commit,
    Push,
    #[serde(untagged)]
    Other(String),
}

/// How a file's box is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tick {
    On,
    Part,
    Off,
}

/// What is ticked, summed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Tally {
    pub picked: usize,
    pub pieces: usize,
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

impl Tally {
    /// "2 of 4 pieces".
    pub fn pieces_line(&self) -> String {
        let noun = if self.pieces == 1 { "piece" } else { "pieces" };
        format!("{} of {} {noun}", self.picked, self.pieces)
    }

    /// "2 files".
    pub fn files_line(&self) -> String {
        let noun = if self.files == 1 { "file" } else { "files" };
        format!("{} {noun}", self.files)
    }
}

/// Which pieces are ticked. Until a person touches a box everything Yi is not editing is; from
/// then on only what they ticked, so a piece that appears or moves later waits for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks(Option<BTreeSet<(String, String)>>);

/// The keys a file's pieces are ticked by: its hunks, or itself when it is one piece.
fn keys(file: &ChangedFile) -> impl Iterator<Item = (String, String)> + '_ {
    let whole = file.hunks.is_empty().then_some(&file.id);
    let ids = file.hunks.iter().chain(whole);
    ids.map(|id| (file.path.clone(), id.clone()))
}

impl Picks {
    /// Whether the piece `id` of `file` is ticked: a hunk's id, or the file's own.
    pub fn has(&self, file: &ChangedFile, id: &str) -> bool {
        match &self.0 {
            _ if file.fixed => false,
            None => !file.editing,
            Some(ticked) => ticked.contains(&(file.path.clone(), id.to_owned())),
        }
    }

    pub fn file(&self, file: &ChangedFile) -> Tick {
        let on = keys(file).filter(|(_, id)| self.has(file, id)).count();
        match on {
            0 => Tick::Off,
            all if all == file.pieces() => Tick::On,
            _ => Tick::Part,
        }
    }

    fn touched(&mut self, files: &[ChangedFile]) -> &mut BTreeSet<(String, String)> {
        if self.0.is_none() {
            let on = files.iter().flat_map(|file| {
                keys(file)
                    .filter(|(_, id)| self.has(file, id))
                    .collect::<Vec<_>>()
            });
            self.0 = Some(on.collect());
        }
        self.0.get_or_insert_default()
    }

    pub fn toggle_hunk(&mut self, files: &[ChangedFile], path: &str, id: &str) {
        let key = (path.to_owned(), id.to_owned());
        let ticked = self.touched(files);
        if !ticked.remove(&key) {
            ticked.insert(key);
        }
    }

    /// Ticks all of the file, or none of it when all of it was.
    pub fn toggle_file(&mut self, files: &[ChangedFile], path: &str) {
        let Some(file) = files.iter().find(|file| file.path == path) else {
            return;
        };
        let was = self.file(file);
        let ticked = self.touched(files);
        for key in keys(file) {
            match was {
                Tick::On => drop(ticked.remove(&key)),
                Tick::Part | Tick::Off => drop(ticked.insert(key)),
            }
        }
    }

    /// Ticks every file, or none when every one was.
    pub fn toggle_all(&mut self, files: &[ChangedFile]) {
        let free = || files.iter().filter(|file| !file.fixed);
        let all = free().all(|file| self.file(file) == Tick::On);
        self.0 = Some(match all {
            true => BTreeSet::new(),
            false => free().flat_map(keys).collect(),
        });
    }

    /// What `_yi/commit` is sent: a file ticked whole by its id, so its mode and name go too.
    pub fn pieces(&self, files: &[ChangedFile]) -> Vec<CommitPiece> {
        let piece = |file: &ChangedFile| {
            let hunks = match self.file(file) {
                Tick::Off => return None,
                Tick::On => Vec::new(),
                Tick::Part => {
                    let hunks = file.hunks.iter().filter(|id| self.has(file, id));
                    hunks.cloned().collect()
                }
            };
            Some(CommitPiece {
                path: file.path.clone(),
                id: file.id.clone(),
                hunks,
            })
        };
        files.iter().filter_map(piece).collect()
    }

    pub fn tally(&self, files: &[ChangedFile]) -> Tally {
        let mut tally = Tally::default();
        for file in files {
            tally.pieces = tally.pieces.saturating_add(file.pieces());
            let (added, removed) = match self.file(file) {
                Tick::Off => continue,
                Tick::On => {
                    tally.picked = tally.picked.saturating_add(file.pieces());
                    (file.added, file.removed)
                }
                Tick::Part => {
                    let sums = file.hunks.iter().zip(file.hunk_sums());
                    let on = sums.filter(|(id, _)| self.has(file, id));
                    on.fold((0_u64, 0_u64), |(added, removed), (_, (a, r))| {
                        tally.picked = tally.picked.saturating_add(1);
                        (added.saturating_add(a), removed.saturating_add(r))
                    })
                }
            };
            tally.files = tally.files.saturating_add(1);
            tally.added = tally.added.saturating_add(added);
            tally.removed = tally.removed.saturating_add(removed);
        }
        tally
    }
}

impl ChangedFile {
    /// The lines each hunk adds and removes.
    pub fn hunk_sums(&self) -> Vec<(u64, u64)> {
        let mut sums: Vec<(u64, u64)> = Vec::new();
        for line in self.patch.lines() {
            if line.starts_with("@@ ") {
                sums.push((0, 0));
            } else if let Some((added, removed)) = sums.last_mut() {
                match line.chars().next() {
                    Some('+') => *added = added.saturating_add(1),
                    Some('-') => *removed = removed.saturating_add(1),
                    _ => {}
                }
            }
        }
        sums
    }
}
