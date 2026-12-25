//! A project's breakpoints under `~/.yi/breakpoints`: every session of the project, in whichever
//! checkout it works, reads one set, and a draft's edit moves the ones below it.

use std::path::{Path, PathBuf};

use yi_types::debug::{Breakpoint, StoredBreakpoints, breakpoints_file, follow};

use crate::file_cache::Stamp;

/// One session's view of its project's set: paths go in and out whole, and rest on disk under
/// the project's folder, so a checkout and the folder it came from share them.
#[derive(Debug, Clone)]
pub(super) struct Marks {
    home: PathBuf,
    at: PathBuf,
    project: PathBuf,
    root: PathBuf,
}

impl Marks {
    pub(super) fn new(home: &Path, project: &Path, root: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            at: breakpoints_file(home, project),
            project: project.to_path_buf(),
            root: root.to_path_buf(),
        }
    }

    pub(super) fn stamp(&self) -> Option<Stamp> {
        Stamp::of(&self.at, None)
    }

    pub(super) fn whole(&self, path: &str) -> String {
        self.root.join(path).to_string_lossy().into_owned()
    }

    fn kept(&self, path: &str) -> String {
        let path = Path::new(path);
        let under = (path.strip_prefix(&self.root)).or_else(|_| path.strip_prefix(&self.project));
        under.unwrap_or(path).to_string_lossy().into_owned()
    }

    fn stored(&self) -> Result<StoredBreakpoints, String> {
        match std::fs::read(&self.at) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("{} is damaged: {error}", self.at.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(StoredBreakpoints::default())
            }
            Err(error) => Err(format!("{}: {error}", self.at.display())),
        }
    }

    pub(super) fn load(&self) -> Result<Vec<Breakpoint>, String> {
        let mut marks = self.stored()?.breakpoints;
        for mark in &mut marks {
            mark.path = self.whole(&mark.path);
        }
        Ok(marks)
    }

    /// Whether the file has edits that are not saved, so the program was not built from them.
    pub(super) fn unsaved(&self, path: &str) -> bool {
        crate::draft::kept(&self.home, Path::new(path)).is_some()
    }

    /// The saved file's line for the line the apps show, which is the unsaved text's.
    pub(super) fn on_disk(&self, path: &str, line: u64) -> u64 {
        let kept = crate::draft::kept(&self.home, Path::new(path));
        kept.map_or(line, |kept| follow(&kept.text, &kept.was, line))
    }

    pub(super) fn as_shown(&self, path: &str, line: u64) -> u64 {
        let kept = crate::draft::kept(&self.home, Path::new(path));
        kept.map_or(line, |kept| follow(&kept.was, &kept.text, line))
    }

    /// Changes the set under its lock, so two apps setting two breakpoints at once keep both.
    fn change(&self, change: impl FnOnce(&mut Vec<Breakpoint>)) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("the breakpoints were not kept: {error}");
        let folder = self.at.parent().unwrap_or(&self.at);
        yi_session::create_owner_only_dir(folder).map_err(failed)?;
        let _lock = yi_session::lock_file(&folder.with_extension("lock")).map_err(failed)?;
        let mut stored = self.stored()?;
        let was = stored.breakpoints.clone();
        change(&mut stored.breakpoints);
        if stored.breakpoints == was {
            return Ok(());
        }
        stored.project = self.project.to_string_lossy().into_owned();
        let bytes = serde_json::to_vec(&stored).map_err(|error| failed(error.into()))?;
        yi_session::replace_file(&self.at, &bytes).map_err(failed)
    }

    pub(super) fn set(&self, mark: &Breakpoint) -> Result<(), String> {
        let mark = Breakpoint {
            path: self.kept(&mark.path),
            hits: 0,
            unbound: None,
            ..mark.clone()
        };
        self.change(|marks| {
            let there = |held: &&mut Breakpoint| (&held.path, held.line) == (&mark.path, mark.line);
            match marks.iter_mut().find(there) {
                Some(held) => *held = mark,
                None => marks.push(mark),
            }
        })
    }

    pub(super) fn clear(&self, path: &str, line: u64) -> Result<(), String> {
        let path = self.kept(path);
        self.change(|marks| marks.retain(|mark| (&mark.path, mark.line) != (&path, line)))
    }

    /// Moves the breakpoints of the file at the whole path `file` as its text went from `was` to
    /// `now`; two that land on one line become one.
    pub(super) fn moved(&self, file: &Path, was: &str, now: &str) -> Result<(), String> {
        let path = self.kept(&file.to_string_lossy());
        if !self.at.is_file() || !self.stored()?.breakpoints.iter().any(|m| m.path == path) {
            return Ok(());
        }
        self.change(|marks| {
            let mut taken = std::collections::BTreeSet::new();
            marks.retain_mut(|mark| {
                if mark.path == path {
                    mark.line = follow(was, now, mark.line);
                }
                taken.insert((mark.path.clone(), mark.line))
            });
        })
    }
}
