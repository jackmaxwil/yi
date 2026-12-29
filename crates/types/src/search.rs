//! Search over a session's folder, the `_yi/search` verb, and [`Finder`], the one client side
//! every app searches and replaces through.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::edits::{Edit, EditState, EditsAsk, EditsKind, EditsParams, EditsResult, FileEdits};

pub const SEARCH_METHOD: &str = "_yi/search";
/// Matches one page holds; a page ends between lines, so a line's own matches may pass it.
pub const SEARCH_PAGE: usize = 500;
/// Matches one search lists over all its pages.
pub const SEARCH_TOTAL: usize = 5_000;
/// Characters of a line a hit carries; the rest is named in its `cut`.
pub const SEARCH_LINE: usize = 400;
/// Bytes of the longest line a pattern is matched on; plain words are matched on any line.
pub const PATTERN_LINE: usize = 10_000;
/// Bytes of the longest replacement: a page carries it once a match.
pub const SEARCH_PUT: usize = 1_000;

/// Bytes of matches and what they become in one search, so its answers, its replace and the undo
/// each fit the 32 MiB line a client takes, where JSON writes a byte as six at worst.
pub const SEARCH_BYTES: usize = 5 << 20;
/// Files one undo names as set aside.
const SAID_FILES: usize = 10;

/// What a person asked for: the fields and switches of the search pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Query {
    pub query: String,
    /// Globs or names, comma between them: only these files, and none of those.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub include: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exclude: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub case: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub word: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub regex: bool,
    /// Each match then carries what it would become; `$1` is a capture of a regex.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace: Option<String>,
}

/// `_yi/search` params. A search with an `app` stops the one that app asked before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchParams {
    pub session_id: String,
    #[serde(default)]
    pub app: String,
    #[serde(flatten)]
    pub query: Query,
    /// The `next` of the page before; absent for the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SearchAfter>,
}

/// Where a page ended, and what the pages up to it counted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchAfter {
    pub path: String,
    pub line: usize,
    pub seen: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub binary: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub large: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub refused: usize,
    /// Lines past [`PATTERN_LINE`], which no pattern was matched on.
    #[serde(skip_serializing_if = "is_zero")]
    pub long: usize,
    /// Of [`SEARCH_BYTES`].
    #[serde(skip_serializing_if = "is_zero")]
    pub bytes: usize,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde calls"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// `_yi/search` result: one page, its files in walk order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub files: Vec<SearchFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<SearchAfter>,
    /// Milliseconds this page took.
    #[serde(default)]
    pub ms: u64,
    /// A newer search of the same app stopped this one; `files` is what it had not reached.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// What was left out and how to reach it, a `[…]` row each, on the last page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One file's hits on this page. Offsets are bytes of the text named by `hash`, as in
/// [`FileEdits`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchFile {
    pub path: String,
    pub hash: String,
    /// The person's unsaved text was searched in place of the file's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsaved: bool,
    pub hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// Counted from 1.
    pub line: usize,
    /// Where `text` begins in the file's text; indentation before the first match is left off.
    pub at: usize,
    pub text: String,
    pub ranges: Vec<SearchRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
}

/// One match: `cut` bytes at `at` of the file's text, and what it would become.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRange {
    pub at: usize,
    pub cut: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub put: Option<String>,
}

/// A stretch of a hit's line as it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    Plain(&'a str),
    Match(&'a str),
    Put(&'a str),
}

impl SearchHit {
    /// What its matches take of [`SEARCH_BYTES`]; nothing where nothing is replaced.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let put = |range: &SearchRange| Some(range.put.as_ref()?.len().saturating_add(range.cut));
        self.ranges.iter().filter_map(put).sum()
    }

    /// The line cut at its matches, each followed by what it would become.
    #[must_use]
    pub fn pieces(&self) -> Vec<Piece<'_>> {
        let mut pieces = Vec::new();
        let mut from = 0_usize;
        for range in &self.ranges {
            let Some(at) = range.at.checked_sub(self.at).filter(|at| *at >= from) else {
                continue;
            };
            let end = at.saturating_add(range.cut);
            let (Some(plain), Some(found)) = (self.text.get(from..at), self.text.get(at..end))
            else {
                break;
            };
            if !plain.is_empty() {
                pieces.push(Piece::Plain(plain));
            }
            pieces.push(Piece::Match(found));
            pieces.extend(range.put.as_deref().map(Piece::Put));
            from = end;
        }
        match self.text.get(from..) {
            Some(rest) if !rest.is_empty() => pieces.push(Piece::Plain(rest)),
            _ => {}
        }
        pieces
    }
}

/// Matches and the files they are in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub matches: usize,
    pub files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    All,
    Some,
    None,
}

/// What came of the last replace or undo, in the words every app shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    /// It did not all go through.
    pub failed: bool,
}

/// What the person left out of one file, as lines of the text `hash` names.
#[derive(Debug, Clone, Default, PartialEq)]
struct Left {
    hash: String,
    /// The whole file is left out, those of its lines still to come too.
    all: bool,
    /// The lines that go the other way than `all`.
    but: BTreeSet<usize>,
    /// The text changed since, so its lines are not the ones left out and none is kept.
    changed: bool,
}

/// An app's side of one search pane: what is typed, the pages that came, what is ticked and what
/// can be undone. Invariant: only the answer to the ask sent last is read, by its number.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Finder {
    app: String,
    wanted: Query,
    /// The query `files` answers.
    shown: Option<Query>,
    out: Option<(u64, Query, bool)>,
    asks: u64,
    /// `wanted` has not been asked yet, or what it found may have changed.
    due: bool,
    next: Option<SearchAfter>,
    files: Arc<Vec<SearchFile>>,
    cut: Vec<String>,
    ms: u64,
    refused: Option<String>,
    left: BTreeMap<String, Left>,
    changing: Option<Change>,
    /// The lines shown were just replaced: what is typed would be put into them a second time.
    replaced: bool,
    /// The lines shown read as they did before a change made since.
    old: bool,
    undo: Vec<FileEdits>,
    said: Option<Said>,
    /// What it changes the lines for, when that is no replace.
    what: Option<EditsKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Replace,
    Undo,
}

impl Finder {
    /// `app` names this pane to the host, so its newer search stops its older one.
    #[must_use]
    pub fn new(app: String) -> Self {
        Self {
            app,
            ..Self::default()
        }
    }

    /// Lines a person did not search for, to be changed all the same: a rename's, say.
    #[must_use]
    pub fn proposing(what: EditsKind, files: Vec<SearchFile>) -> Self {
        let wanted = Query {
            replace: Some(String::new()),
            ..Query::default()
        };
        Self {
            shown: Some(wanted.clone()),
            wanted,
            files: Arc::new(files),
            what: Some(what),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn query(&self) -> &Query {
        &self.wanted
    }

    /// Takes what is typed now; true when it asks for another search.
    pub fn want(&mut self, query: Query) -> bool {
        if query == self.wanted {
            return false;
        }
        let same = |a: &Query, b: &Query| {
            let bare = |query: &Query| Query {
                replace: None,
                ..query.clone()
            };
            bare(a) == bare(b)
        };
        // Ticks outlive a new replacement, and no other change: they name lines this query found.
        if !same(&query, &self.wanted) {
            self.left.clear();
        }
        self.wanted = query;
        (self.due, self.replaced) = (true, false);
        if self.wanted.query.is_empty() {
            let kept = (std::mem::take(&mut self.undo), self.said.take());
            *self = Self {
                app: std::mem::take(&mut self.app),
                wanted: std::mem::take(&mut self.wanted),
                asks: self.asks,
                changing: self.changing,
                undo: kept.0,
                said: kept.1,
                ..Self::default()
            };
        }
        true
    }

    /// Asks for the same search again, as the person does: the files may have changed.
    pub fn again(&mut self) {
        self.replaced = false;
        self.stale();
    }

    fn stale(&mut self) {
        self.due = !self.wanted.query.is_empty();
    }

    /// Whether [`Finder::ask`] has a search to send.
    #[must_use]
    pub fn owes(&self) -> bool {
        self.due || (self.out.is_none() && self.next.is_some())
    }

    /// The next search to send, if any, under the number its answer is read by.
    pub fn ask(&mut self, session_id: &str) -> Option<(u64, SearchParams)> {
        if !self.owes() {
            return None;
        }
        let first = std::mem::take(&mut self.due);
        self.asks = self.asks.saturating_add(1);
        self.out = Some((self.asks, self.wanted.clone(), first));
        let mut query = self.wanted.clone();
        query.replace.take_if(|_| self.replaced);
        let params = SearchParams {
            session_id: session_id.to_owned(),
            app: self.app.clone(),
            query,
            after: self.next.take().filter(|_| !first),
        };
        Some((self.asks, params))
    }

    /// Reads the answer to ask number `ask`; one that is not the last sent changes nothing.
    pub fn answered(&mut self, ask: u64, answer: Result<SearchResult, String>) {
        let Some((_, query, first)) = self.out.take_if(|(out, ..)| *out == ask) else {
            return;
        };
        if first {
            (self.next, self.ms, self.refused) = (None, 0, None);
            // With another search owed, this one was sent before the change was made.
            self.old &= self.due;
            Arc::make_mut(&mut self.files).clear();
            self.cut.clear();
        }
        self.shown = Some(query);
        let page = match answer {
            Ok(page) if page.stopped => return self.stale(),
            Ok(page) => page,
            Err(why) => {
                self.refused = Some(why);
                return;
            }
        };
        let files = Arc::make_mut(&mut self.files);
        for file in page.files {
            if let Some(left) = self.left.get_mut(&file.path)
                && left.hash != file.hash
            {
                *left = Left {
                    hash: file.hash.clone(),
                    all: true,
                    changed: true,
                    ..Left::default()
                };
            }
            match files.last_mut().filter(|last| last.path == file.path) {
                Some(last) if last.hash == file.hash => last.hits.extend(file.hits),
                // It changed between the two pages, so the lines of the first are not its lines now.
                Some(last) => {
                    *last = file;
                    self.due = true;
                }
                None => files.push(file),
            }
        }
        self.cut.extend(page.cut);
        self.ms = self.ms.saturating_add(page.ms);
        self.next = page.next;
    }

    /// The connection dropped what was out: the search is asked again, a change is not.
    pub fn lost(&mut self) {
        self.unanswered();
        self.unsure();
    }

    /// The search sent got no answer, so it is asked again.
    pub fn unanswered(&mut self) {
        if self.out.take().is_some() {
            self.stale();
        }
    }

    /// The change sent got no answer, so nobody can say what it did.
    pub fn unsure(&mut self) {
        if self.changing.take().is_some() {
            self.said = Some(Said {
                text: "The connection dropped before the answer came. Search again to see what was replaced.".to_owned(),
                failed: true,
            });
            self.old = true;
            self.again();
        }
    }

    /// Never changed in place while a [`std::sync::Weak`] of it is held, so what was worked out from
    /// the files holds as long as that one points here.
    #[must_use]
    pub fn files(&self) -> &Arc<Vec<SearchFile>> {
        &self.files
    }

    #[must_use]
    pub fn cut(&self) -> &[String] {
        &self.cut
    }

    /// Why there is no answer: a pattern that does not parse, or a host that cannot search.
    #[must_use]
    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    #[must_use]
    pub fn ms(&self) -> u64 {
        self.ms
    }

    /// More of the answer is on its way.
    #[must_use]
    pub fn searching(&self) -> bool {
        self.due || self.out.is_some() || self.next.is_some()
    }

    /// What is on screen is the whole answer to what is typed.
    #[must_use]
    pub fn settled(&self) -> bool {
        !self.searching() && self.refused.is_none() && self.shown.as_ref() == Some(&self.wanted)
    }

    #[must_use]
    pub fn found(&self) -> Count {
        count(&self.files, |_, _| true)
    }

    #[must_use]
    pub fn chosen(&self) -> Count {
        count(&self.files, |path, line| self.keeps(path, line))
    }

    #[must_use]
    pub fn keeps(&self, path: &str, line: usize) -> bool {
        let left = self.left.get(path);
        left.is_none_or(|left| left.all == left.but.contains(&line))
    }

    /// The file changed after a part of it was left out, so all of it waits to be ticked again.
    #[must_use]
    pub fn changed_since(&self, path: &str) -> bool {
        self.left.get(path).is_some_and(|left| left.changed)
    }

    #[must_use]
    pub fn tick(&self, file: &SearchFile) -> Tick {
        let kept = (file.hits.iter()).filter(|hit| self.keeps(&file.path, hit.line));
        match kept.count() {
            0 => Tick::None,
            all if all == file.hits.len() => Tick::All,
            _ => Tick::Some,
        }
    }

    /// Keeps or drops a line, or with no line the whole file.
    pub fn toggle(&mut self, path: &str, line: Option<usize>) {
        let Some(file) = self.files.iter().find(|file| file.path == path) else {
            return;
        };
        if line.is_none() && self.tick(file) != Tick::All {
            self.left.remove(path);
            return;
        }
        let hash = file.hash.clone();
        let left = self.left.entry(path.to_owned()).or_default();
        (left.hash, left.changed) = (hash, false);
        match line {
            Some(line) if left.but.remove(&line) => {}
            Some(line) => _ = left.but.insert(line),
            None => (left.all, left.but) = (true, BTreeSet::new()),
        }
        // With all of it put back there is nothing to keep out should the file change. One left out
        // whole may have lines still to come.
        let whole = !left.all || !self.searching();
        let file = self.files.iter().find(|file| file.path == path);
        if whole && file.is_some_and(|file| self.tick(file) == Tick::All) {
            self.left.remove(path);
        }
    }

    /// The lines shown may not be in the files any more: a change is being made, or was, and they
    /// have not been found again.
    #[must_use]
    pub fn old(&self) -> bool {
        (self.old || self.changing.is_some()) && !self.files.is_empty()
    }

    /// The lines ticked, in the order shown; none while they are [`Finder::old`].
    pub fn picked(&self) -> impl Iterator<Item = (&SearchFile, &SearchHit)> {
        let files = self.files.iter().filter(|_| !self.old());
        files.flat_map(|file| {
            let kept = |hit: &&SearchHit| self.keeps(&file.path, hit.line);
            file.hits.iter().filter(kept).map(move |hit| (file, hit))
        })
    }

    /// The matches a press of Replace would change now; none while anything is still on its way,
    /// or on lines just replaced until they are searched for again.
    #[must_use]
    pub fn replaces(&self) -> Option<Count> {
        let still = self.changing.is_none() && !self.replaced;
        let ready = still && self.settled() && self.wanted.replace.is_some();
        Some(self.chosen()).filter(|chosen| ready && chosen.matches > 0)
    }

    /// The change to send: every edit of the files still ticked, and the ids of those kept.
    pub fn replace(&mut self, session_id: &str) -> Option<EditsParams> {
        self.replaces()?;
        let (mut files, mut keep) = (Vec::new(), Vec::new());
        for file in self.files.iter() {
            let mut edits = Vec::new();
            let had = keep.len();
            for hit in &file.hits {
                for range in &hit.ranges {
                    let id = [file.path.as_str(), ":", &range.at.to_string()].concat();
                    if self.keeps(&file.path, hit.line) {
                        keep.push(id.clone());
                    }
                    edits.push(Edit {
                        id,
                        at: range.at,
                        cut: range.cut,
                        put: range.put.clone().unwrap_or_default(),
                    });
                }
            }
            if keep.len() > had {
                files.push(FileEdits {
                    path: file.path.clone(),
                    hash: Some(file.hash.clone()),
                    edits,
                });
            }
        }
        self.changing = Some(Change::Replace);
        Some(EditsParams {
            session_id: session_id.to_owned(),
            files,
            ask: EditsAsk::Apply { keep: Some(keep) },
            what: self.what.clone(),
        })
    }

    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && self.changing.is_none()
    }

    pub fn undo(&mut self, session_id: &str) -> Option<EditsParams> {
        if !self.can_undo() {
            return None;
        }
        self.changing = Some(Change::Undo);
        Some(EditsParams {
            session_id: session_id.to_owned(),
            files: self.undo.clone(),
            ask: EditsAsk::Apply { keep: None },
            what: self.what.as_ref().map(|_| EditsKind::Undo),
        })
    }

    #[must_use]
    pub fn changing(&self) -> bool {
        self.changing.is_some()
    }

    #[must_use]
    pub fn said(&self) -> Option<&Said> {
        self.said.as_ref()
    }

    /// Reads the answer to a replace or an undo, and asks for the search again.
    pub fn changed(&mut self, answer: Result<EditsResult, String>) {
        let Some(change) = self.changing.take() else {
            return;
        };
        self.old = true;
        self.again();
        let result = match answer {
            Ok(result) => result,
            Err(text) => {
                self.said = Some(Said { text, failed: true });
                return;
            }
        };
        // Our own change moves no line, so what was left out of the file still is.
        for file in &result.files {
            let left = (self.left.get_mut(&file.path)).filter(|_| file.state == EditState::Made);
            if let Some(left) = left {
                left.hash.clone_from(&file.hash);
            }
        }
        let made = result.made();
        let stopped: Vec<String> = (result.told())
            .map(|file| match (&file.state, &file.why) {
                (EditState::Moved, _) if change == Change::Undo => {
                    format!("{} changed since and stays as it is", file.path)
                }
                (EditState::Moved, _) => format!("{} changed since", file.path),
                (EditState::Refused, Some(why)) if change == Change::Undo => {
                    format!("{} stays as it is ({why})", file.path)
                }
                (_, Some(why)) => format!("{}: {why}", file.path),
                _ => format!("{} was not changed", file.path),
            })
            .collect();
        let (did, none) = match (change, &self.what) {
            (Change::Undo, _) => ("Put back", "Nothing was put back"),
            (_, None) => ("Replaced", "Nothing was replaced"),
            (_, Some(EditsKind::Rename)) => ("Renamed", "Nothing was renamed"),
            (_, Some(_)) => ("Changed", "Nothing was changed"),
        };
        let files = if made.1 == 1 { "file" } else { "files" };
        let mut text = match made.1 {
            0 => none.to_owned(),
            _ => format!("{did} {} in {} {files}", made.0, made.1),
        };
        // An undo names each file it sets aside: no later press names it again.
        let named = if change == Change::Undo {
            SAID_FILES
        } else {
            1
        };
        for (at, stopped) in stopped.iter().take(named).enumerate() {
            text.push_str(if at == 0 { ": " } else { "; " });
            text.push_str(stopped);
        }
        let all = stopped.len();
        if all > named {
            text.push_str(&match change {
                Change::Undo => format!(
                    "; [… {named} of {all} files named (SAID_FILES {SAID_FILES}); search again to see them all]"
                ),
                Change::Replace => format!(", and {} more", all.saturating_sub(named)),
            });
        }
        let failed = (result.files.iter()).any(|file| file.state == EditState::Failed);
        if change == Change::Replace && made.1 > 0 && failed {
            text.push_str(
                ". The files after it are as they were. Undo puts back what was changed.",
            );
        }
        match change {
            Change::Undo => {
                // One that changed since, or takes no edit, must not hold up the others.
                let stands = |back: &FileEdits| {
                    let mut files = result.files.iter();
                    Some(&files.find(|file| file.path == back.path)?.state)
                };
                self.undo.retain(|back| {
                    let state = stands(back);
                    !matches!(
                        state,
                        Some(EditState::Made | EditState::Moved | EditState::Refused)
                    )
                });
                // A write that failed may do better next time, after the others.
                (self.undo).sort_by_key(|back| stands(back) == Some(&EditState::Failed));
                if !stopped.is_empty() && !self.undo.is_empty() {
                    text.push_str(". Undo again puts back the others.");
                }
            }
            Change::Replace if made.1 > 0 => (self.undo, self.replaced) = (result.undo, true),
            Change::Replace => {}
        }
        self.said = Some(Said {
            text,
            failed: !stopped.is_empty(),
        });
    }
}

fn count(files: &[SearchFile], keeps: impl Fn(&str, usize) -> bool) -> Count {
    let mut count = Count::default();
    for file in files {
        let kept = (file.hits.iter()).filter(|hit| keeps(&file.path, hit.line));
        let matches: usize = kept.map(|hit| hit.ranges.len()).sum();
        count.matches = count.matches.saturating_add(matches);
        count.files = count.files.saturating_add(usize::from(matches > 0));
    }
    count
}

/// Lines one press of Add to chat adds, in every app.
pub const SEARCH_ADD: usize = 12;

/// The code of a host whose worker is being swapped: what was asked was not carried out.
pub const BUSY: i64 = -32000;
/// What a change met by [`BUSY`] came to.
pub const RESTARTING: &str = "Yi was restarting, so nothing was changed. Try again.";

/// Why a host refused, in the words every app shows; a host older than the verb has no such method.
#[must_use]
pub fn refusal(error: &Value) -> String {
    const METHOD_NOT_FOUND: i64 = -32601;
    match error.get("code").and_then(Value::as_i64) {
        Some(METHOD_NOT_FOUND) => {
            "This Yi is too old to search files. Update Yi there, then search again.".to_owned()
        }
        _ => (error.get("message").and_then(Value::as_str))
            .unwrap_or("Yi gave no reason.")
            .to_owned(),
    }
}
