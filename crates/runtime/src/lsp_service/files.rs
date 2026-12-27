//! What a language server is told of the files: how each asker reads one, and which moved.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use yi_lsp::model::LanguageRef;
use yi_permission::{CatastrophicContext, ReadGate};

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

    pub(super) fn text(&self, abs: &Path) -> Result<String, String> {
        let opened = self.gate.open(abs, &self.walls);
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
            let disk = crate::draft::file_text(abs, self.gate.open(abs, &self.walls));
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

/// Files one look at a project reads the stamps of; a larger project is watched in part.
pub(super) const WATCHED: usize = 20_000;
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

/// The project's files a server of `language` reads, under the ignore rules every search has.
pub(super) fn project(root: &Path, language: &LanguageRef) -> Seen {
    let files = yi_tools::list_files(root, WATCHED).into_iter();
    let read = files.filter(|path| {
        let path = Path::new(path);
        let name = path.file_name().and_then(|name| name.to_str());
        serves(language, path) || name.is_some_and(|name| PROJECT_FILES.contains(&name))
    });
    read.filter_map(|path| {
        let abs = root.join(path);
        FileStamp::read(&abs).map(|stamp| (abs, stamp))
    })
    .collect()
}

/// What moved between two looks, as the protocol numbers it: 1 made, 2 changed, 3 gone.
pub(super) fn changes(old: &Seen, now: &Seen) -> Vec<(PathBuf, u8)> {
    let moved = now.iter().filter_map(|(path, stamp)| match old.get(path) {
        None => Some((path.clone(), 1)),
        Some(was) if was != stamp => Some((path.clone(), 2)),
        Some(_) => None,
    });
    let gone = old.keys().filter(|path| !now.contains_key(*path));
    moved.chain(gone.map(|path| (path.clone(), 3))).collect()
}
