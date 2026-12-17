//! The commits `git rev-list --left-right` lists on either side of a base.

use std::path::Path;

use super::probe_git;

/// The commits HEAD has past `base`, and the ones `base` has past HEAD, as git's full hashes: one
/// `rev-list --left-right <base>...HEAD`, the range both the tree state and the host's commit
/// listing read.
pub(crate) fn sides(
    path: &Path,
    base: &str,
    deadline: std::time::Instant,
) -> Result<(Vec<String>, Vec<String>), String> {
    let listed = probe_git(
        path,
        &[
            "rev-list",
            "--left-right",
            &yi_types::lane::sides_range(base),
        ],
        deadline,
    )?;
    Ok(yi_types::lane::sides_of(&listed))
}
