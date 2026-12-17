//! The credential stores every gate shares: one list, so a new store is protected everywhere.

use std::path::{Path, PathBuf};

use super::{CatastrophicContext, lexical_normalize};

/// Credential stores, protected recursively: destroying one private key inside
/// ~/.ssh is as damaging as destroying the directory. yi's own provider logins, OAuth profiles
/// and MCP OAuth tokens are keys too (#887), and so are the CLI logins egress would carry (#598),
/// and a kernel's connection file, whose key runs code in that kernel over loopback (#599).
pub(crate) const PROTECTED_CREDENTIAL_SUBPATHS: [&str; 19] = [
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".yi/mcp/tokens",
    ".yi/providers/tokens",
    ".yi/oauth",
    ".yi/kernel-connections",
    ".config/gh",
    ".config/fgj",
    ".config/gcloud",
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".password-store",
];

/// The credential stores under `home`, the one list the destroy gate, the read gate, the bash
/// read belt and the sandbox's deny-read all take (D323).
pub fn credential_stores(home: &Path) -> Vec<PathBuf> {
    PROTECTED_CREDENTIAL_SUBPATHS
        .iter()
        .map(|sub| lexical_normalize(&home.join(sub)))
        .collect()
}

/// Keys a contained `yi mcp` reads, so no sandbox profile hides them: the MCP config and session
/// store keep each stdio server's `env` (#906). The read gate and the bash read belt refuse them.
const CONTAINED_KEY_FILES: [&str; 2] = [".yi/mcp.json", ".yi/mcp/sessions.json"];

pub(crate) fn stores(context: &CatastrophicContext) -> Vec<PathBuf> {
    let Some(home) = context.home_dir.as_deref() else {
        return Vec::new();
    };
    let files = CONTAINED_KEY_FILES
        .iter()
        .map(|sub| lexical_normalize(&home.join(sub)));
    credential_stores(home).into_iter().chain(files).collect()
}
