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

/// A lane is a checkout of the project it was cut from, so it shares that project's answer.
fn project(root: &Path) -> PathBuf {
    let dirs = yi_permission::git_dirs(root);
    let common = dirs.last().filter(|dir| dir.ends_with(".git"));
    let project = common.and_then(|dir| dir.parent()).unwrap_or(root);
    let project = project.canonicalize();
    project.unwrap_or_else(|_| root.to_path_buf())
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
