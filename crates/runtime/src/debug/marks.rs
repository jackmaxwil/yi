//! A project's breakpoints under `~/.yi/breakpoints`, one set for every session and checkout of it.
//! Each line is kept with the text it was set in, and found again in what a checkout's file says.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::os::unix::fs::MetadataExt;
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

    /// Puts `mark`, whose line counts in `text`, where the first of `gone` stood, under the set's
    /// lock. The file's others then count in `text` too, so a file has one text, not one for each.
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
        if let Some(Breakpoint { path, text, .. }) = &mark
            && let Some(now) = text.as_ref().and_then(|name| stored.texts.get(name))
        {
            let (now, mut maps) = (Arc::from(now.as_str()), Maps::default());
            for held in held.iter_mut().filter(|held| held.path == *path) {
                let was = held.text.as_ref().and_then(|name| stored.texts.get(name));
                let Some(was) = was.map(|was| Arc::from(was.as_str())) else {
                    continue;
                };
                // A line that is not in this text stays with its own, for the branch that has it.
                if let (line, true) = maps.moved(path, &was, &now, held.line) {
                    (held.line, held.text) = (line, text.clone());
                }
            }
        }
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

/// What files say now, words not saved among them. A file has one text from one look to the next,
/// so every line of it that is shown counts in the same one.
#[derive(Default)]
pub(super) struct Texts(HashMap<String, (Stamps, Option<Arc<str>>)>);

impl Texts {
    pub(super) fn now(&mut self, home: &Path, path: &str) -> Option<Arc<str>> {
        let read = || {
            let seen = stamps(home, Path::new(path));
            // A draft of a file with both kinds of line end holds them as they are; see `saved`.
            let draft = kept(home, Path::new(path)).map(|draft| draft.text.replace("\r\n", "\n"));
            (seen, draft.map(Arc::from).or_else(|| saved(path)))
        };
        let (_, text) = self.0.entry(path.to_owned()).or_insert_with(read);
        text.clone()
    }

    /// Lets go of each file that changed, and says whether one did.
    pub(super) fn look(&mut self, home: &Path) -> bool {
        let held = self.0.len();
        self.0
            .retain(|path, (seen, _)| stamps(home, Path::new(path)) == *seen);
        self.0.len() < held
    }
}

/// The saved file, which is what a program is built from and run from.
pub(super) fn saved(path: &str) -> Option<Arc<str>> {
    let meta = std::fs::metadata(path).ok()?;
    let fits = usize::try_from(meta.len()).is_ok_and(|len| len <= MAX_DRAFT);
    let text = (meta.is_file() && fits).then(|| std::fs::read_to_string(path).ok())??;
    Some(text.replace("\r\n", "\n").into())
}

/// Whether the file at `path` was written after `ms`, by the time only the system sets.
pub(super) fn written_since(path: &str, ms: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| {
        let part = meta.ctime_nsec().div_euclid(1_000_000);
        let written = meta.ctime().saturating_mul(1000).saturating_add(part);
        u64::try_from(written).is_ok_and(|written| written > ms)
    })
}

/// The newest maps kept of one file, which has a few texts at a time: a breakpoint's, the one that
/// runs and the one shown.
const MAPS: usize = 8;
/// Lines rewritten one for one that are still taken for the lines they were.
const REWRITTEN: u64 = 50;

/// Where the lines of each file's text went in another, worked out once for the two.
#[derive(Default)]
pub(super) struct Maps(HashMap<String, VecDeque<Map>>);

struct Map {
    was: Arc<str>,
    now: Arc<str>,
    lines: Vec<Option<u64>>,
}

impl Maps {
    /// Where `line` of the text `was`, counted from 1, is in `now`, and whether that is certain:
    /// a line that is gone is given the place under the last line kept above it.
    pub(super) fn moved(
        &mut self,
        path: &str,
        was: &Arc<str>,
        now: &Arc<str>,
        line: u64,
    ) -> (u64, bool) {
        let same = |a: &Arc<str>, b: &Arc<str>| Arc::ptr_eq(a, b) || a == b;
        if same(was, now) {
            return (line, true);
        }
        let held = self.0.entry(path.to_owned()).or_default();
        if !held.iter().any(|m| same(&m.was, was) && same(&m.now, now)) {
            let lines = line_map(was, now);
            let (was, now) = (Arc::clone(was), Arc::clone(now));
            held.push_front(Map { was, now, lines });
            held.truncate(MAPS);
        }
        let map = held.iter().find(|m| same(&m.was, was) && same(&m.now, now));
        map.and_then(|map| map.moved(line)).unwrap_or((line, true))
    }
}

/// Where each line of `was` is in `now`, blanks at its end aside. One in no place is looked for
/// between the lines around it by its words alone: a format indents a file anew and adds lines.
fn line_map(was: &str, now: &str) -> Vec<Option<u64>> {
    let trimmed = |text: &str, trim: fn(&str) -> &str| {
        let lines: Vec<&str> = text.lines().map(trim).collect();
        lines.join("\n")
    };
    let map = |trim| yi_tools::diff::line_map(&trimmed(was, trim), &trimmed(now, trim)).0;
    let mut lines = map(str::trim_end);
    if lines.iter().all(Option::is_some) {
        return lines;
    }
    // Incident: the blank lines, all that a format had left as they were, stood between a line and
    // its place, and a breakpoint went to the wrong one as if certain.
    for (to, line) in lines.iter_mut().zip(was.lines()) {
        to.take_if(|_| line.trim().is_empty());
    }
    let words = map(str::trim);
    let mut next = u64::MAX;
    let under = lines.iter().rev().map(|to| {
        next = to.unwrap_or(next);
        next
    });
    let under: Vec<u64> = under.collect();
    let mut over = 0;
    for ((to, word), under) in lines.iter_mut().zip(words).zip(under.into_iter().rev()) {
        *to = to.or(word.filter(|word| over < *word && *word < under));
        over = to.unwrap_or(over);
    }
    lines
}

impl Map {
    fn moved(&self, line: u64) -> Option<(u64, bool)> {
        let at = usize::try_from(line).ok()?.checked_sub(1)?;
        let (above, rest) = self.lines.split_at_checked(at)?;
        if let Some(to) = rest.first()? {
            return Some((*to, true));
        }
        let gone = |lines: usize| u64::try_from(lines).unwrap_or(u64::MAX);
        let over = gone(above.iter().rev().take_while(|to| to.is_none()).count());
        let under = gone(rest.iter().take_while(|to| to.is_none()).count());
        let from = above.iter().rev().flatten().next().copied().unwrap_or(0);
        let last = gone(self.now.lines().count());
        let next = rest.iter().flatten().next().copied();
        let next = next.unwrap_or(last.saturating_add(1));
        let new = next.saturating_sub(from).saturating_sub(1);
        let old = over.saturating_add(under);
        let rewritten = old == new && old <= REWRITTEN || old == 1 && new > 0;
        let to = from.saturating_add(over).saturating_add(1);
        Some((to.min(next).min(last).max(1), rewritten))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{MAPS, Maps, Texts};

    /// Dies with a breakpoint left on its number, sent to the wrong line by a second edit of the
    /// file below it, or put on another line with no word of it when its own is gone.
    #[test]
    fn a_line_is_found_again_by_its_text() {
        let was = "a\né\nb\nb\nc";
        for (now, from, to) in [
            ("new\na\né\nb\nb\nc", 2, (3, true)),
            ("é\nb\nb\nc", 2, (1, true)),
            ("new\na\né\nb\nb\nchanged\nd", 2, (3, true)),
            ("new\na\né changed\nb\nb\nc", 2, (3, true)),
            ("a\nc", 3, (2, false)),
            ("a\nboth\nb\nb\nc", 1, (1, true)),
            ("a\né\none\nc", 3, (3, false)),
            ("a\né\none\ntwo\nc", 4, (4, true)),
            ("a\né\none\ntwo\nthree\nc", 4, (4, false)),
            ("", 4, (1, false)),
            ("new\na\n{\n  é\n  b\n  b\nc", 3, (5, true)),
            ("new\na\n{\n  é\n  b\n  b\nc", 2, (4, true)),
            (was, 9, (9, true)),
        ] {
            let mut maps = Maps::default();
            let moved = maps.moved("f", &Arc::from(was), &Arc::from(now), from);
            assert_eq!(moved, to, "{now:?} from {from}");
        }
    }

    /// Dies with a breakpoint in one of two methods that read the same gone to a wrong line, as if
    /// certain, once `ruff format` turned tabs to spaces and set the blank lines right.
    #[test]
    fn a_formatted_file_keeps_every_line_of_words() {
        let was = include_str!("../../tests/fixtures/format/tabs.py");
        let now = include_str!("../../tests/fixtures/format/ruff.py");
        let worded = |text: &str| -> Vec<u64> {
            let lines = (1_u64..).zip(text.lines());
            let worded = lines.filter(|(_, line)| !line.trim().is_empty());
            worded.map(|(nth, _)| nth).collect()
        };
        let mut maps = Maps::default();
        let (from, to) = (worded(was), worded(now));
        assert_eq!(from.len(), to.len());
        for (from, to) in from.into_iter().zip(to) {
            let moved = maps.moved("f", &Arc::from(was), &Arc::from(now), from);
            assert_eq!(moved, (to, true), "line {from}");
        }
        // Blanks at the end of one line only, which its twin never had.
        for (from, to) in [(1, 1), (2, 3), (3, 4)] {
            let (was, now) = (
                Arc::from("é()  \né()\né()  "),
                Arc::from("é()\nnew\né()\né()"),
            );
            let moved = maps.moved("g", &was, &now, from);
            assert_eq!(moved, (to, true), "line {from}");
        }
    }

    /// Dies with some breakpoints left where they were for good: a file saved while its lines were
    /// being looked up gave two texts to one look, and the next saw no change.
    #[test]
    fn a_file_has_one_text_from_one_look_to_the_next() -> std::io::Result<()> {
        let dir = crate::scratch::Scratch::new("yi-debug-texts")?;
        let file = dir.join("é.py");
        let path = file.display().to_string();
        let mut texts = Texts::default();
        std::fs::write(&file, "one")?;
        assert_eq!(texts.now(&dir, &path).as_deref(), Some("one"));
        std::fs::write(&file, "three")?;
        assert_eq!(texts.now(&dir, &path).as_deref(), Some("one"));
        assert!(texts.look(&dir));
        assert_eq!(texts.now(&dir, &path).as_deref(), Some("three"));
        assert!(!texts.look(&dir));
        Ok(())
    }

    /// Dies with a map worked out for every frame and breakpoint of a stop: a deep stack in an
    /// edited file held everything for half a minute.
    #[test]
    fn two_texts_of_a_file_are_compared_once() {
        let mut maps = Maps::default();
        let now = |n: usize| Arc::from(format!("new\n{n}\na\né\nb").as_str());
        for line in 1..=120_u64 {
            // Read again from the disk each time, so only the words are the same.
            maps.moved("f", &Arc::from("a\né\nb"), &now(0), line % 3 + 1);
            assert_eq!(maps.0["f"].len(), 1, "line {line}");
        }
        for n in 1..=MAPS {
            maps.moved("f", &Arc::from("a\né\nb"), &now(n), 1);
        }
        assert_eq!(maps.0["f"].len(), MAPS, "a text typed over is let go");
    }
}
