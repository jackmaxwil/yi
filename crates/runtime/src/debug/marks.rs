//! A project's breakpoints under `~/.yi/breakpoints`, one set for every session and checkout of it.
//! Each line is kept with the text it was set in, and found again in what a checkout's file says.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use yi_types::debug::{Breakpoint, StoredBreakpoints, breakpoints_file};
use yi_types::draft::{MAX_DRAFT, hash};

use crate::draft::{Stamps, kept, stamps};
use crate::file_cache::Stamp;

/// One session's view of its project's set: paths go in and out whole, and rest on disk under
/// the project's folder, so a checkout and the folder it came from share them.
pub(super) struct Marks {
    at: PathBuf,
    project: PathBuf,
    root: PathBuf,
}

impl Marks {
    pub(super) fn new(home: &Path, project: &Path, root: &Path) -> Self {
        Self {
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

    pub(super) fn load(&self) -> Result<StoredBreakpoints, String> {
        let mut stored = self.stored()?;
        for mark in &mut stored.breakpoints {
            mark.path = self.whole(&mark.path);
        }
        Ok(stored)
    }

    /// Takes `gone` out of the set and puts `mark`, whose line counts in `text`, where the first
    /// of them stood. Under the set's lock, so two apps setting two breakpoints at once keep both.
    pub(super) fn put(
        &self,
        gone: &[Breakpoint],
        mark: Option<(Breakpoint, Option<Arc<str>>)>,
    ) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("the breakpoints were not kept: {error}");
        let folder = self.at.parent().unwrap_or(&self.at);
        yi_session::create_owner_only_dir(folder).map_err(failed)?;
        let _lock = yi_session::lock_file(&folder.with_extension("lock")).map_err(failed)?;
        let mut stored = self.stored()?;
        let mark = mark.map(|(mark, text)| Breakpoint {
            path: self.kept(&mark.path),
            text: text.map(|text| {
                let name = hash(text.as_bytes());
                stored.texts.insert(name.clone(), text.to_string());
                name
            }),
            hits: 0,
            unbound: None,
            ..mark
        });
        let gone: Vec<Breakpoint> = (gone.iter())
            .map(|mark| Breakpoint {
                path: self.kept(&mark.path),
                ..mark.clone()
            })
            .chain(mark.clone())
            .collect();
        let goes = |held: &Breakpoint| gone.iter().any(|gone| same(gone, held));
        let held = &mut stored.breakpoints;
        let at = held.iter().position(goes).unwrap_or(held.len());
        held.retain(|held| !goes(held));
        held.splice(at..at, mark);
        let used: BTreeSet<&String> = held.iter().filter_map(|held| held.text.as_ref()).collect();
        stored.texts.retain(|name, _| used.contains(name));
        stored.project = self.project.to_string_lossy().into_owned();
        let bytes = serde_json::to_vec(&stored).map_err(|error| failed(error.into()))?;
        yi_session::replace_file(&self.at, &bytes).map_err(failed)
    }
}

/// One line of one text of one file: what a breakpoint is, whatever else about it changes.
pub(super) fn same(a: &Breakpoint, b: &Breakpoint) -> bool {
    (&a.path, &a.text, a.line) == (&b.path, &b.text, b.line)
}

/// What files say now, words not saved among them, each read again when it moved.
#[derive(Default)]
pub(super) struct Texts(HashMap<String, (Stamps, Option<Arc<str>>)>);

impl Texts {
    pub(super) fn now(&mut self, home: &Path, path: &str) -> Option<Arc<str>> {
        let seen = stamps(home, Path::new(path));
        if let Some((held, text)) = self.0.get(path)
            && *held == seen
        {
            return text.clone();
        }
        let draft = kept(home, Path::new(path)).map(|draft| Arc::from(draft.text));
        let text = draft.or_else(|| saved(path));
        self.0.insert(path.to_owned(), (seen, text.clone()));
        text
    }

    pub(super) fn moved(&self, home: &Path) -> bool {
        let mut held = self.0.iter();
        held.any(|(path, (seen, _))| stamps(home, Path::new(path)) != *seen)
    }
}

/// The saved file, which is what a program is built from and run from.
pub(super) fn saved(path: &str) -> Option<Arc<str>> {
    let meta = std::fs::metadata(path).ok()?;
    let fits = usize::try_from(meta.len()).is_ok_and(|len| len <= MAX_DRAFT);
    let text = (meta.is_file() && fits).then(|| std::fs::read_to_string(path).ok())??;
    Some(text.replace("\r\n", "\n").into())
}

/// Where `line` of the text `was`, counted from 1, is in `now`: on its own words, and when those
/// were changed, as far under the last line kept above it as the new text allows.
pub(super) fn moved(was: &str, now: &str, line: u64) -> u64 {
    if was == now {
        return line;
    }
    let (map, _) = yi_tools::diff::line_map(was, now);
    let Some(at) = usize::try_from(line).ok().and_then(|n| n.checked_sub(1)) else {
        return line;
    };
    let Some((above, rest)) = map.split_at_checked(at) else {
        return line;
    };
    if let Some(Some(to)) = rest.first() {
        return *to;
    }
    let mut kept = above.iter().rev().zip(1_u64..);
    let under = kept.find_map(|(to, down)| Some(to.as_ref()?.saturating_add(down)));
    let last = u64::try_from(now.lines().count()).unwrap_or(u64::MAX);
    let bound = rest.iter().flatten().next().copied().unwrap_or(last);
    under.unwrap_or(line).min(bound).max(1)
}

#[cfg(test)]
mod tests {
    use super::moved;

    /// Dies with a breakpoint left on its number, or sent to the wrong line by a second edit of
    /// the file below it.
    #[test]
    fn a_line_is_found_again_by_its_text() {
        let was = "a\né\nb\nb\nc";
        for (now, from, to) in [
            ("new\na\né\nb\nb\nc", 2, 3),
            ("é\nb\nb\nc", 2, 1),
            ("new\na\né\nb\nb\nchanged\nd", 2, 3),
            ("new\na\né changed\nb\nb\nc", 2, 3),
            ("a\nc", 3, 2),
            ("", 4, 1),
            (was, 9, 9),
        ] {
            assert_eq!(moved(was, now, from), to, "{now:?} from {from}");
        }
    }
}
