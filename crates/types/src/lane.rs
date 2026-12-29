//! Lane shapes: a pooled worktree slot's state on disk and the landing event.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A forge pull request number; the identity a landing is polled and merged by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrNumber(pub u32);

impl std::fmt::Display for PrNumber {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "#{}", self.0)
    }
}

/// `<pool>/<n>.json`: what a slot remembers between the processes that use it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotState {
    /// The commit the tree was last reset to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Hash of the toolchain lockfile the slot last synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm: Option<WarmReceipt>,
    /// The session id holding the slot; `None` once released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The session id that held the slot before it was released: it gets the slot back if it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// The warmer's receipt: which base and lockfile it built, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WarmReceipt {
    pub base: String,
    pub lockfile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// `None` while the warmer runs or after a claim killed it mid-run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub started_ms: u64,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `<pool>/seen.json`: lockfile hashes a session synced on claim, the only ones
/// the idle warmer may build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenLockfiles {
    #[serde(default)]
    pub hashes: Vec<String>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Green,
    Red,
    #[serde(untagged)]
    Other(String),
}

impl JobState {
    pub fn glyph(&self) -> &'static str {
        match self {
            Self::Queued => "○",
            Self::Running => "⟳",
            Self::Green => "●",
            Self::Red => crate::status_mark::StatusMark::Failed.glyph(),
            Self::Other(_) => crate::status_mark::StatusMark::Unknown.glyph(),
        }
    }
}

/// One gate job as the forge reports it; the name is bounded by the parser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LandingJob {
    pub name: String,
    pub state: JobState,
}

/// Where a lane's work is on its way to `main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Landing {
    Unlanded,
    Pushed {
        branch: String,
    },
    Open {
        pr: PrNumber,
        jobs: Vec<LandingJob>,
        /// Commits `main` gained under the branch since it was pushed.
        behind: u32,
    },
    Merged {
        pr: PrNumber,
    },
}

/// `lanes` in config: worktree-first sessions, the slot count, and the land command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LanesConfig {
    pub enabled: Option<bool>,
    pub slots: Option<u8>,
    /// A program plus arguments run in the lane with the title appended, in place of the
    /// built-in push-and-open; a repo whose landing has its own verbs names them here.
    pub land: Option<Vec<String>>,
}

/// What a lane's branch would land: the diff against its merge base with main.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchDiff {
    pub base: String,
    pub files: Vec<(String, u64, u64)>,
    pub patch: String,
    pub untracked: usize,
    /// The diff runs to the working tree, uncommitted edits in it; else to the branch's last commit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// `git diff --numstat -z` as git wrote it, sent with `worktree`: names unquoted and never
    /// joined by ` => `, `-` counts for a binary file. Absent when the listing passed its cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numstat_z: Option<String>,
    /// `git diff --name-status -z` as git wrote it, sent with `worktree`: each file's letter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_status_z: Option<String>,
    /// The untracked listing stopped at its byte or time cap: `untracked` is a floor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untracked_cut: bool,
    /// Each untracked file as a new-file patch, sent with `worktree`; past the patch cap it ends
    /// on a whole file with a `[…]` row naming the files kept of those listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked_patch: Option<String>,
}

/// `_yi/branch_diff` params: `worktree` asks for the working tree's edits beside the commits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BranchDiffParams {
    #[serde(default)]
    pub worktree: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// `_yi/revert_hunk`: puts one hunk of a file's change against the base back in the session's
/// folder; the result is empty, a refusal says why nothing was put back.
pub const REVERT_HUNK_METHOD: &str = "_yi/revert_hunk";

/// `_yi/revert_hunk` params: `path` under the folder, and `hunk`, the hunk's lines as shown, each
/// with its sign and no `@@` header, so a hunk that changed since is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertHunkParams {
    pub path: String,
    #[serde(default)]
    pub hunk: String,
    /// Instead of `hunk`: a piece `_yi/changes` listed, which goes back to the last commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// `_yi/merge`: brings a Yi checkout's branch into its project folder with `git merge --no-ff`,
/// or with `dry` only says what that would take; never a push, never another folder.
pub const MERGE_METHOD: &str = "_yi/merge";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeParams {
    #[serde(default)]
    pub dry: bool,
    /// Ends the merge under way there; sent with `dry`, which an older host reads alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop: bool,
}

/// What a merge would take: the checkout's `branch` into `base` in the folder `home`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePlan {
    pub branch: String,
    pub base: String,
    pub home: String,
    pub commits: u64,
    pub files: u64,
}

/// `_yi/merge` result: the `plan`, or why not now (`refused`, with `uncommitted` when the work
/// is all uncommitted); a merge that ran says how it went in `said`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<MergePlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncommitted: bool,
    /// Refused since a merge is under way in the project folder, which `stop` ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    /// The files both branches changed on the same lines: refused until `_yi/bring` settles them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clashes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

/// `_yi/commits`: the commits in a session's folder since a time, newest first, or one's patch.
pub const COMMITS_METHOD: &str = "_yi/commits";

/// `_yi/commits` params: `since` in unix milliseconds, `skip` the commits a client already shows;
/// `commit` asks for that commit's patch in place of the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default)]
    pub skip: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// One commit as `_yi/commits` lists it: its short hash, subject, unix seconds and files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRow {
    pub sha: String,
    pub subject: String,
    pub at: u64,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ahead: bool,
}

/// `_yi/commits` result: a page of commits and whether older ones remain, or one commit's patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsResult {
    #[serde(default)]
    pub commits: Vec<CommitRow>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
}

/// The branch a session or child holds in its tree.
pub fn branch_for_session(session: &str) -> String {
    format!("yi/{session}")
}

/// The range `git rev-list --left-right` lists the sides of `base` from: `base...HEAD`.
pub fn sides_range(base: &str) -> String {
    format!("{base}...HEAD")
}

/// The commits HEAD has that `base` lacks and the ones `base` has that HEAD lacks, parsed from
/// `git rev-list --left-right <sides_range(base)>`, as git's full hashes.
pub fn sides_of(listed: &str) -> (Vec<String>, Vec<String>) {
    let (mut ahead, mut behind) = (Vec::new(), Vec::new());
    for line in listed.lines() {
        if let Some(rest) = line.strip_prefix('>') {
            ahead.push(rest.to_owned());
        } else if let Some(rest) = line.strip_prefix('<') {
            behind.push(rest.to_owned());
        }
    }
    (ahead, behind)
}

/// A commit row the ahead mark is set on, by its sha.
pub trait Ahead {
    fn sha(&self) -> &str;
    fn set_ahead(&mut self, ahead: bool);
}

/// Marks each row `ahead` whose sha is one of the full hashes `ahead` lists.
pub fn mark_ahead<T: Ahead>(rows: &mut [T], ahead: &[String]) {
    for row in rows {
        let on = ahead.iter().any(|full| full.starts_with(row.sha()));
        row.set_ahead(on);
    }
}

impl Ahead for CommitRow {
    fn sha(&self) -> &str {
        &self.sha
    }
    fn set_ahead(&mut self, ahead: bool) {
        self.ahead = ahead;
    }
}
