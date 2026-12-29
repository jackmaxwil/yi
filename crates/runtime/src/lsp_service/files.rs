//! What a language server is told of the files: how each asker reads one, and which moved.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use yi_lsp::model::LanguageRef;
use yi_lsp::registry::reads;
use yi_permission::{CatastrophicContext, ReadGate};
use yi_tools::search::{WALK_CAP, walk};

/// Invariant: ctime moves with every write, so an edit that keeps its length and puts its
/// timestamp back is still seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStamp {
    id: (u64, u64),
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    pub(super) fn read(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            id: (meta.dev(), meta.ino()),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// Whether `abs` may read otherwise than when a question was asked at `since`, whose server had
/// been `told` of the files: a stamp in whole seconds can be the same after a second write.
pub(super) fn written_since(abs: &Path, since: Duration, told: Option<&Seen>) -> bool {
    let Some(stamp) = FileStamp::read(abs) else {
        return true;
    };
    match told.and_then(|told| told.get(abs)) {
        Some(told) if told != &stamp => true,
        Some(_) if stamp.changed.1 != 0 => false,
        _ => reaches(stamp.changed, since),
    }
}

/// Invariant: a system stamps a file with its last tick, and some keep whole seconds alone, so a
/// time that may be as late as `since` counts as later.
fn reaches((seconds, nanos): (i64, i64), since: Duration) -> bool {
    let seconds = Duration::from_secs(u64::try_from(seconds).unwrap_or_default());
    let nanos = Duration::from_nanos(u64::try_from(nanos).unwrap_or_default());
    let coarse = if nanos.is_zero() { 1_000 } else { 10 };
    let latest = seconds.saturating_add(nanos);
    latest.saturating_add(Duration::from_millis(coarse)) > since
}

/// The file's stamp, then its draft's.
pub(super) type Stamps = [Option<FileStamp>; 2];

/// How one asker reads files: a person's app reads the unsaved text where there is one, the
/// model the file itself, and neither what the read tool would not open.
#[derive(Clone)]
pub(crate) struct View {
    pub(super) drafts: Option<PathBuf>,
    gate: Arc<ReadGate>,
    walls: Vec<PathBuf>,
}

impl View {
    pub(super) fn new(home: Option<&Path>, root: &Path, walls: &[PathBuf], drafts: bool) -> Self {
        let mut context = CatastrophicContext::detect(root);
        context.home_dir = home.map(Path::to_path_buf).or(context.home_dir);
        Self {
            drafts: home.filter(|_| drafts).map(Path::to_path_buf),
            gate: Arc::new(ReadGate::new(&context)),
            walls: walls.to_vec(),
        }
    }

    /// Whether `abs` is in a key store or behind a wall, wherever either links to.
    pub(crate) fn hides(&self, abs: &Path) -> bool {
        self.gate.denies(abs) || yi_tools::walled(&self.walls, abs)
    }

    pub(super) fn stamps(&self, abs: &Path) -> Stamps {
        let draft = self.drafts.as_ref();
        let draft = draft.map(|home| yi_types::draft::draft_file(home, abs));
        [
            FileStamp::read(abs),
            draft.as_deref().and_then(FileStamp::read),
        ]
    }

    fn open(&self, abs: &Path) -> std::io::Result<std::fs::File> {
        let judged = self.gate.judge_read(abs, &self.walls);
        judged.and_then(|()| crate::fetch::regular(abs))?;
        self.gate.open(abs, &self.walls)
    }

    pub(super) fn text(&self, abs: &Path) -> Result<String, String> {
        let opened = self.open(abs);
        let kept_out = matches!(&opened, Err(why) if why.kind() == ErrorKind::PermissionDenied);
        let draft = self.drafts.as_ref().filter(|_| !kept_out);
        match draft.and_then(|home| crate::draft::unsaved_text(home, abs)) {
            Some(text) => Ok(text),
            None => crate::draft::file_text(abs, opened),
        }
    }

    /// Whether the asker reads words in `abs` that are not on the disk.
    pub(super) fn unsaved(&self, abs: &Path) -> bool {
        let home = self.drafts.as_ref();
        let draft = home.and_then(|home| crate::draft::unsaved_text(home, abs));
        draft.is_some_and(|draft| {
            let disk = crate::draft::file_text(abs, self.open(abs));
            disk.is_ok_and(|disk| disk != draft)
        })
    }
}

pub(super) fn kind(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map_or_else(|| path.to_owned(), |ext| format!(".{ext} files"))
}

/// `path` by its real place when that is a file under `root`, itself already real.
pub(super) fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let abs = root.join(path).canonicalize().ok()?;
    abs.starts_with(root).then_some(abs)
}

pub(super) fn serves(language: &LanguageRef, path: &Path) -> bool {
    let extension = path.extension().and_then(|ext| ext.to_str());
    extension.is_some_and(|ext| language.has_extension(ext))
}

pub(super) fn rel_of(root: &Path, abs: &Path) -> Option<String> {
    abs.strip_prefix(root)
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

/// The files a language server reads that one look at a project reads the stamps of: a project
/// with more is watched in part, which [`Look::part`] says.
pub(super) const WATCHED: usize = 20_000;
/// A file that is gone, as the protocol numbers what moved.
pub(super) const GONE: u8 = 3;
/// The files that say what a project is, whatever language it is in.
const PROJECT_FILES: [&str; 12] = [
    "Cargo.toml",
    "Cargo.lock",
    "go.mod",
    "go.sum",
    "go.work",
    "package.json",
    "tsconfig.json",
    "jsconfig.json",
    "pyproject.toml",
    "ty.toml",
    "compile_commands.json",
    "compile_flags.txt",
];

pub(super) type Seen = BTreeMap<PathBuf, FileStamp>;

/// What one look at a project found.
pub(super) struct Look {
    pub(super) seen: Seen,
    /// What is not looked at, in words.
    pub(super) part: Option<String>,
}

/// Whether what moved at `path` is news to a server of `language`.
fn heeds(language: &LanguageRef, path: &Path) -> bool {
    let extension = path.extension().and_then(|ext| ext.to_str());
    let name = path.file_name().and_then(|name| name.to_str());
    extension.is_some_and(|ext| reads(language, ext))
        || name.is_some_and(|name| PROJECT_FILES.contains(&name))
}

/// The project's files a server of `language` reads, under the ignore rules every search has.
/// Incident: files of every kind counted against the limit, so a folder of pictures hid the code.
pub(super) fn project(root: &Path, language: &LanguageRef, most: usize) -> Look {
    let (mut seen, mut all) = (Seen::new(), 0_usize);
    let walked = walk(root, &[], &mut |path| {
        if heeds(language, path) {
            all = all.saturating_add(1);
            let stamp = (all <= most).then(|| FileStamp::read(path)).flatten();
            seen.extend(stamp.map(|stamp| (path.to_path_buf(), stamp)));
        }
        true
    });
    let (kept, server) = (all.min(most), language.server());
    let limits = format!("limits: {most} files, {WALK_CAP} folder entries");
    let part = match (walked.refused, walked.stopped, all > most) {
        // Incident: nothing in a home folder was watched, and no app was told.
        (true, ..) => Some(
            "No file here is watched for changes: a home folder, a system folder and a key store \
             are never read through. Restart Language Servers reads them again."
                .to_owned(),
        ),
        (_, true, _) => Some(format!(
            "Too many files to watch them all (watched: {kept} that {server} reads; {limits}). \
             Restart Language Servers reads the rest."
        )),
        (_, _, true) => Some(format!(
            "Only {kept} of the {all} files {server} reads here are watched for changes \
             ({limits}). Restart Language Servers reads the rest."
        )),
        _ => None,
    };
    Look { seen, part }
}

/// What moved between two looks, and of the files an edit `named`, as the protocol numbers it: 1
/// made, 2 changed, 3 gone.
pub(super) fn changes(
    old: &Seen,
    now: &Seen,
    named: &[PathBuf],
    language: &LanguageRef,
) -> Vec<(PathBuf, u8)> {
    let moved = now.iter().filter_map(|(path, stamp)| match old.get(path) {
        None => Some((path.clone(), 1)),
        Some(was) if was != stamp => Some((path.clone(), 2)),
        Some(_) => None,
    });
    // One a look no longer reaches may still be there.
    let gone = (old.keys()).filter(|path| !now.contains_key(*path) && !path.exists());
    let mut moved: Vec<_> = moved.chain(gone.map(|path| (path.clone(), GONE))).collect();
    for path in named {
        let told = now.contains_key(path) || moved.iter().any(|(told, _)| told == path);
        if !told && heeds(language, path) {
            // Whether it was there before is not known: a file that was made is read either way.
            moved.push((path.clone(), if path.exists() { 1 } else { GONE }));
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with old places laid on a file that was written in the tick, or on a disk that keeps
    /// whole seconds in the second, in which the question was asked.
    #[test]
    fn a_file_written_about_when_the_question_was_asked_counts_as_written_after_it() {
        let asked = Duration::new(100, 500_000_000);
        for (stamp, later) in [
            ((100, 500_000_000), true),
            ((100, 490_000_001), true),
            ((100, 490_000_000), false),
            ((100, 0), true),
            ((99, 0), false),
            ((101, 0), true),
            ((-1, 5), false),
        ] {
            assert_eq!(reaches(stamp, asked), later, "{stamp:?}");
        }
    }

    /// Dies with a folder that no walk enters taken for one whose every change is heard.
    #[test]
    fn a_folder_no_walk_enters_says_that_nothing_in_it_is_watched() {
        let language = LanguageRef::Builtin(&yi_lsp::registry::LANGUAGES[0]);
        let look = project(Path::new("/"), &language, WATCHED);
        assert!(look.seen.is_empty());
        let part = look.part.unwrap_or_default();
        assert!(part.starts_with("No file here is watched"), "{part}");
    }
}
