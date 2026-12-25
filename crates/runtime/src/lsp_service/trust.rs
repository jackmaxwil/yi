//! Whether a folder's own code may run to help with its language: asked once a folder, from any
//! app, and kept beside the other trust answers, so `yi trust` lists and takes it back.

use std::path::{Path, PathBuf};

use yi_lsp::model::TrustProfile;

use crate::ext::{Trust as Grant, TrustGate};

const SOURCE: &str = "languages";
const YES: &str = "runs the project's code";
const NO: &str = "reads only";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Nobody has said, so nothing of the project runs.
    Unasked,
    Restricted,
    Trusted,
}

impl Trust {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unasked => "unasked",
            Self::Restricted => "restricted",
            Self::Trusted => "trusted",
        }
    }

    pub(super) fn profile(self) -> TrustProfile {
        match self {
            Self::Trusted => TrustProfile::Convenient,
            Self::Unasked | Self::Restricted => TrustProfile::Restricted,
        }
    }
}

/// What an answer is kept under: the folder's own real path, or for a lane the project it was cut
/// from, which was asked about already.
fn project(root: &Path) -> PathBuf {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    lane_of(&root).unwrap_or(root)
}

/// The project whose own git names `root` as a checkout of it. Invariant: a `.git` file in the
/// folder is the folder's word alone, so it counts only where the project points back at it.
fn lane_of(root: &Path) -> Option<PathBuf> {
    let link = root.join(".git").canonicalize().ok()?;
    let dirs = yi_permission::git_dirs(root);
    let [own, common] = dirs.as_slice() else {
        return None;
    };
    let (own, common) = (own.canonicalize().ok()?, common.canonicalize().ok()?);
    let back = std::fs::read_to_string(own.join("gitdir")).ok()?;
    let back = own.join(back.trim()).canonicalize().ok()?;
    let named = own.parent() == Some(&common.join("worktrees")) && back == link;
    let project = common.parent().filter(|_| common.ends_with(".git"))?;
    named.then(|| project.to_path_buf())
}

pub(super) fn of(set: Option<TrustProfile>, home: Option<&Path>, root: &Path) -> Trust {
    match set {
        Some(TrustProfile::Convenient) => return Trust::Trusted,
        Some(TrustProfile::Restricted) => return Trust::Restricted,
        None => {}
    }
    let Some(home) = home else {
        return Trust::Unasked;
    };
    let (gate, project) = (TrustGate::new(home), project(root));
    let said = |answer| gate.trust_of(&project, SOURCE, answer) == Grant::Granted;
    match (said(YES), said(NO)) {
        (true, _) => Trust::Trusted,
        (false, true) => Trust::Restricted,
        (false, false) => Trust::Unasked,
    }
}

pub(super) fn answer(home: &Path, root: &Path, trusted: bool) -> Result<(), String> {
    let answer = if trusted { YES } else { NO };
    TrustGate::new(home).keep(&project(root), SOURCE, answer)
}
