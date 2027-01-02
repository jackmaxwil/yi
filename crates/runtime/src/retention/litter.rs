//! What a process that died left half made, known by the pid in its name, and the versions of a
//! tool that a newer one took the place of.
use std::path::{Path, PathBuf};

use super::{SNAPSHOTS_KEPT, TOMB, entries, folders, idle, is_dead};

const ASIDE: &str = ".old-";
const VERIFY: &str = "yi-verify-";

/// A check's copy of the project. Invariant: it stays in the temp folder, the one place outside
/// the project a check's box lets it write.
pub(crate) fn verify_dir(nonce: &str) -> PathBuf {
    temp().join(format!("{VERIFY}{}-{nonce}", std::process::id()))
}

fn temp() -> PathBuf {
    std::env::temp_dir() // nosemgrep: yi-rust-temp-dir the pid and a nonce name each check's copy; the sweep only lists.
}

/// What comes before the pid in a name made in each folder. Invariant: a name is taken for Yi's only
/// in the folder Yi makes it in, so a person's own `tool.old-2024` beside `yi` is never touched.
const MADE: [(&str, &[&str]); 5] = [
    (".local/bin", &[".yi-new-", "yi.old-"]),
    (
        ".yi",
        &[
            ".verify-",
            ".skills-new-",
            ".install.json.",
            "python.tmp-",
            "python.old-",
        ],
    ),
    (".yi/uv", &[".staging-"]),
    (".yi/debug", &[""]),
    (".yi/visuals", &["page-"]),
];

pub(super) fn left(home: &Path) -> Vec<PathBuf> {
    let tools = [".yi/plugins", ".yi/lsp"].map(|kind| folders(&home.join(kind)));
    let fixed = MADE.iter().map(|(dir, _)| home.join(dir));
    fixed
        .chain(tools.into_iter().flatten())
        .chain([temp()])
        .flat_map(|dir| entries(&dir))
        .filter(|path| maker(path).is_some())
        .collect()
}

/// The pid of what made `path`, where its name says one.
fn maker(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let dir = path.parent()?;
    let of_tool = |kind: &str| dir.parent().is_some_and(|up| up.ends_with(kind));
    let rest = if of_tool(".yi/plugins") {
        (name.strip_prefix(".staging-"))
            .or_else(|| Some(name.strip_prefix('.')?.rsplit_once(ASIDE)?.1))
    } else if of_tool(".yi/lsp") {
        name.split_once("-stage-").map(|(_, rest)| rest)
    } else if dir == temp() {
        name.strip_prefix(VERIFY)
    } else {
        let (_, marks) = MADE.iter().find(|(made, _)| dir.ends_with(made))?;
        marks.iter().find_map(|mark| name.strip_prefix(mark))
    }?;
    let (pid, after) = rest.split_at(
        rest.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len()),
    );
    let whole = after.is_empty() || after.starts_with('-') || after == TOMB;
    pid.parse().ok().filter(|_| whole)
}

/// Invariant: what was moved aside is the only copy until the new one is in its place, so it goes
/// only beside that.
pub(super) fn is_orphaned(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let replaced = name.rsplit_once(ASIDE).is_none_or(|(of, _)| {
        let of = of.strip_prefix('.').unwrap_or(of);
        !of.is_empty() && path.with_file_name(of).exists()
    });
    replaced && maker(path).is_some_and(is_dead)
}

/// Every installed version of `uv` and of a language server, and what a removal of one left.
pub(super) fn versions(home: &Path) -> Vec<PathBuf> {
    let servers = folders(&home.join(".yi/lsp"));
    let tools = std::iter::once(home.join(".yi/uv")).chain(servers);
    tools
        .flat_map(|tool| folders(&tool))
        .filter(|dir| {
            let whole = dir.to_string_lossy();
            version(Path::new(whole.strip_suffix(TOMB).unwrap_or(&whole))).is_some()
        })
        .collect()
}

fn version(dir: &Path) -> Option<Vec<u64>> {
    let name = dir.file_name()?.to_str()?;
    name.split('.').map(|part| part.parse().ok()).collect()
}

/// Whether a later version has been beside `dir` for a month, in which an older Yi sharing this
/// home would have run the one in it, and this Yi does not start it.
pub(super) fn is_superseded(dir: &Path) -> bool {
    let pinned = [
        Path::new(".yi/uv").join(yi_kernel::uv_install::UV_VERSION),
        crate::lsp_distribution::installed_at(),
    ];
    // Installed by one rename of a whole folder, so one that is there is whole.
    let later = (dir.parent().map(folders).unwrap_or_default().iter())
        .any(|other| version(other) > version(dir) && idle(other) > SNAPSHOTS_KEPT);
    later && !pinned.iter().any(|own| dir.ends_with(own))
}
