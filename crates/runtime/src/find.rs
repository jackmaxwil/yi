//! `_yi/search`: a person's search of the folder a session works in, over the text an editor would
//! show, so a match's bytes are the ones an edit set names.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use globset::{GlobBuilder, GlobMatcher};
use regex::Regex;
use yi_permission::{CatastrophicContext, ReadGate};
use yi_tools::search::{How, Opened, matcher, open, walk};
use yi_types::draft::{MAX_DRAFT, StoredDraft, hash};
use yi_types::search::{
    PATTERN_LINE, Query, SEARCH_BYTES, SEARCH_LINE, SEARCH_PAGE, SEARCH_PUT, SEARCH_TOTAL,
    SearchAfter, SearchFile, SearchHit, SearchRange, SearchResult,
};

use crate::draft::{drafts, reads_as};

/// Files read between two looks at whether the page is full or a newer search came.
const BATCH: usize = 512;
const READERS: usize = 8;
/// A page ends here with what it has, so a rare word in a huge folder shows as it is found.
const SLICE: Duration = Duration::from_millis(150);
/// Characters of a clipped line kept before its first match.
const LEAD: usize = 60;

/// A comma list of globs and names. A word with no slash is any file or folder of that name.
struct Names(Vec<GlobMatcher>);

impl Names {
    fn parse(list: &str) -> Result<Self, String> {
        let (mut words, mut depth) = (vec![String::new()], 0_usize);
        for c in list.chars() {
            match c {
                '{' => depth = depth.saturating_add(1),
                '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    words.push(String::new());
                    continue;
                }
                _ => {}
            }
            if let Some(word) = words.last_mut() {
                word.push(c);
            }
        }
        let mut globs = Vec::new();
        for word in &words {
            let word = word.trim();
            let word = word.strip_prefix("./").unwrap_or(word).trim_matches('/');
            if word.is_empty() {
                continue;
            }
            let any = if word.contains('/') { "" } else { "**/" };
            for glob in [format!("{any}{word}"), format!("{any}{word}/**")] {
                let glob = GlobBuilder::new(&glob).literal_separator(true).build();
                let glob = glob.map_err(|error| format!("{word}: {}", error.kind()))?;
                globs.push(glob.compile_matcher());
            }
        }
        Ok(Self(globs))
    }

    fn name(&self, path: &Path) -> bool {
        self.0.iter().any(|glob| glob.is_match(path))
    }
}

/// What a match becomes. `$1` and `${1}` are a regex's captures, `$$` is a dollar, and any other
/// `$` stands for itself, so a price or a shell variable is not silently dropped.
enum Put {
    None,
    Same(String),
    Captures(String),
}

impl Put {
    fn of(query: &Query, matcher: &Regex) -> Self {
        let Some(put) = &query.replace else {
            return Self::None;
        };
        if !query.regex {
            return Self::Same(put.clone());
        }
        let mut out = String::with_capacity(put.len());
        let mut rest = put.as_str();
        while let Some((before, after)) = rest.split_once('$') {
            out.push_str(before);
            let braced = after.strip_prefix('{').and_then(|in_| in_.split_once('}'));
            let end = after.find(|c: char| !c.is_ascii_digit());
            let digits = after.split_at_checked(end.unwrap_or(after.len()));
            let (name, left) = braced.or(digits).unwrap_or(("", after));
            let named = match name.parse::<usize>() {
                Ok(at) => at < matcher.captures_len(),
                Err(_) => matcher.capture_names().flatten().any(|have| have == name),
            };
            if named {
                out.push_str(&format!("${{{name}}}"));
                rest = left;
            } else {
                out.push_str("$$");
                rest = after.strip_prefix('$').unwrap_or(after);
            }
        }
        out.push_str(rest);
        Self::Captures(out)
    }
}

/// The matches of one line that begins at `from`; an empty match is none.
fn ranges(matcher: &Regex, put: &Put, line: &str, from: usize) -> Vec<SearchRange> {
    let range = |found: regex::Match<'_>, put: Option<String>| SearchRange {
        at: from.saturating_add(found.start()),
        cut: found.len(),
        put,
    };
    let full = |found: &regex::Match<'_>| !found.is_empty();
    match put {
        Put::Captures(put) => (matcher.captures_iter(line))
            .filter_map(|caps| {
                let found = caps.get(0).filter(full)?;
                let mut out = String::new();
                caps.expand(put, &mut out);
                Some(range(found, Some(out)))
            })
            .take(SEARCH_TOTAL)
            .collect(),
        Put::Same(put) => (matcher.find_iter(line).filter(full))
            .map(|found| range(found, Some(put.clone())))
            .take(SEARCH_TOTAL)
            .collect(),
        Put::None => (matcher.find_iter(line).filter(full))
            .map(|found| range(found, None))
            .take(SEARCH_TOTAL)
            .collect(),
    }
}

/// The line as it is shown: its indentation off, and at most [`SEARCH_LINE`] characters round the
/// first match.
fn shown(line: &str, from: usize, ranges: &[SearchRange]) -> (usize, String, Option<String>) {
    let first = ranges.first().map_or(0, |range| range.at);
    let first = first.saturating_sub(from);
    let indent = line
        .len()
        .saturating_sub(line.trim_start().len())
        .min(first);
    let text = line.get(indent..).unwrap_or(line);
    let all = text.chars().count();
    let more = (ranges.len() >= SEARCH_TOTAL).then(|| {
        format!("[… the first {SEARCH_TOTAL} matches of this line are listed (SEARCH_TOTAL {SEARCH_TOTAL}); replace these and search again for the rest]")
    });
    if all <= SEARCH_LINE {
        return (from.saturating_add(indent), text.to_owned(), more);
    }
    let head = line.get(indent..first).unwrap_or_default();
    let skip = head.chars().count().saturating_sub(LEAD);
    let start = (text.char_indices().nth(skip)).map_or(0, |(at, _)| at);
    let kept: String = text.chars().skip(skip).take(SEARCH_LINE).collect();
    let count = kept.chars().count();
    let cut = format!(
        "[… {count} of {all} characters shown (SEARCH_LINE {SEARCH_LINE}); open the file for the rest]"
    );
    let at = from.saturating_add(indent).saturating_add(start);
    (at, kept, Some(more.unwrap_or(cut)))
}

/// Everything one search asks of every file.
struct Asked<'a> {
    matcher: Regex,
    /// The words are a pattern, which a long line can hold for minutes.
    pattern: bool,
    put: Put,
    gate: ReadGate,
    drafts: HashMap<PathBuf, StoredDraft>,
    root: &'a Path,
    after: &'a SearchAfter,
}

/// One file as the search left it.
enum Read {
    /// The files before it fill the page.
    Unread,
    /// The hits, none where nothing matched, and the lines past [`PATTERN_LINE`] left out.
    Text(SearchFile, Vec<usize>),
    None,
    Binary,
    Large,
    Refused,
}

impl Asked<'_> {
    fn name<'p>(&self, path: &'p Path) -> Option<&'p str> {
        path.strip_prefix(self.root).ok()?.to_str()
    }

    fn read(&self, path: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Read {
        let draft = self.drafts.get(path);
        let text = match draft {
            Some(draft) => draft.text.clone(),
            None => match open(&self.gate, path, &[]) {
                Opened::Gone => return Read::None,
                Opened::Refused => return Read::Refused,
                // The whole file, as an edit judges it: one found and not editable stops a replace.
                Opened::Bytes(bytes) if bytes.contains(&0) => return Read::Binary,
                Opened::Bytes(bytes) if bytes.len() > MAX_DRAFT => return Read::Large,
                Opened::Bytes(bytes) => match String::from_utf8(bytes) {
                    Ok(text) => reads_as(text).0,
                    Err(_) => return Read::Binary,
                },
            },
        };
        let Some(name) = self.name(path) else {
            return Read::None;
        };
        let from = match name == self.after.path {
            true => self.after.line,
            false => 0,
        };
        // A byte order mark is no part of the first line, and still counts in its offsets.
        let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut at = text.len().saturating_sub(body.len());
        let (mut hits, mut long) = (Vec::new(), Vec::new());
        let mut held = Held::default();
        for (index, line) in body.split('\n').enumerate() {
            if stop() {
                break;
            }
            let begins = at;
            at = at.saturating_add(line.len()).saturating_add(1);
            if index < from {
                continue;
            }
            let number = index.saturating_add(1);
            if self.pattern && line.len() > PATTERN_LINE {
                long.push(number);
                continue;
            }
            // A mixed file's text keeps its `\r`s, and they are no part of what a line says.
            let line = line.strip_suffix('\r').unwrap_or(line);
            let ranges = ranges(&self.matcher, &self.put, line, begins);
            if !ranges.is_empty() {
                // One line past a full page says that there are more, and the next page reads them.
                let full = held.matches >= SEARCH_PAGE;
                let (at, text, cut) = shown(line, begins, &ranges);
                #[rustfmt::skip]
                let hit = SearchHit { line: number, at, text, ranges, cut };
                held.add(&hit);
                hits.push(hit);
                if full || self.spent(held.bytes) {
                    break;
                }
            }
        }
        if hits.is_empty() && long.is_empty() {
            return Read::None;
        }
        let file = SearchFile {
            path: name.to_owned(),
            hash: hash(text.as_bytes()),
            unsaved: draft.is_some(),
            hits,
        };
        Read::Text(file, long)
    }

    /// Whether `bytes` on this page pass what the pages before it left of [`SEARCH_BYTES`].
    fn spent(&self, bytes: usize) -> bool {
        self.after.bytes.saturating_add(bytes) > SEARCH_BYTES
    }

    /// `files` read side by side, their answers in the order given.
    fn read_all(&self, files: &[PathBuf], stop: &(dyn Fn() -> bool + Sync)) -> Vec<Read> {
        // The file to read next, and what those before it hold.
        let taken = Mutex::new((0_usize, Held::default()));
        let taken = || taken.lock().unwrap_or_else(PoisonError::into_inner);
        let reader = || {
            let mut mine = Vec::new();
            loop {
                let (at, before) = {
                    let mut taken = taken();
                    let now = *taken;
                    taken.0 = now.0.saturating_add(1);
                    now
                };
                let Some(file) = files.get(at).filter(|_| !stop()) else {
                    return mine;
                };
                // Incident: 512 files of a word that becomes 1,000 bytes held 2.8 GB for one page.
                let full = before.matches >= SEARCH_PAGE || self.spent(before.bytes);
                if full && self.name(file).is_some() {
                    mine.push((at, Read::Unread));
                    return mine;
                }
                let read = self.read(file, stop);
                if let Read::Text(file, _) = &read {
                    file.hits.iter().for_each(|hit| taken().1.add(hit));
                }
                mine.push((at, read));
            }
        };
        let mut read: Vec<(usize, Read)> = std::thread::scope(|scope| {
            let readers: Vec<_> = (0..READERS).map(|_| scope.spawn(reader)).collect();
            (readers.into_iter())
                .flat_map(|reader| reader.join().unwrap_or_default())
                .collect()
        });
        read.sort_unstable_by_key(|(at, _)| *at);
        read.into_iter().map(|(_, read)| read).collect()
    }
}

#[derive(Clone, Copy, Default)]
struct Held {
    matches: usize,
    bytes: usize,
}

impl Held {
    fn add(&mut self, hit: &SearchHit) {
        self.matches = self.matches.saturating_add(hit.ranges.len());
        self.bytes = self.bytes.saturating_add(hit.bytes());
    }
}

/// A page being filled from files in walk order.
struct Page {
    files: Vec<SearchFile>,
    held: usize,
    after: SearchAfter,
    /// The next match would pass [`SEARCH_BYTES`], so the list ends here.
    spent: bool,
}

impl Page {
    /// Takes `file`'s hits; false once the page is full or the search has listed all it lists,
    /// which is known only when a match is left over.
    fn take(&mut self, mut file: SearchFile, long: &[usize]) -> bool {
        let mut fits = 0_usize;
        for hit in &file.hits {
            if self.held >= SEARCH_PAGE || self.after.seen >= SEARCH_TOTAL {
                break;
            }
            let bytes = self.after.bytes.saturating_add(hit.bytes());
            if bytes > SEARCH_BYTES {
                self.spent = true;
                break;
            }
            self.after.bytes = bytes;
            fits = fits.saturating_add(1);
            self.held = self.held.saturating_add(hit.ranges.len());
            self.after.seen = self.after.seen.saturating_add(hit.ranges.len());
        }
        let whole = fits == file.hits.len();
        file.hits.truncate(fits);
        let last = file.hits.last().map_or(0, |hit| hit.line);
        if !whole {
            // The next page begins here, so no file before it is read, or counted, twice.
            self.after.path.clone_from(&file.path);
            self.after.line = last;
        }
        let long = long.iter().filter(|line| whole || **line <= last).count();
        self.after.long = self.after.long.saturating_add(long);
        if fits > 0 {
            self.files.push(file);
        }
        whole
    }
}

/// Answers one page of `query` over `root`; `stop` ends it early for a newer search.
pub fn search(
    home: &Path,
    root: &Path,
    query: &Query,
    after: Option<SearchAfter>,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<SearchResult, String> {
    let asked_at = Instant::now();
    let stopped = || SearchResult {
        stopped: true,
        ..SearchResult::default()
    };
    if query.query.is_empty() {
        return Err("there is nothing to search for".to_owned());
    }
    if let Some(put) = query.replace.as_ref().map(String::len)
        && put > SEARCH_PUT
    {
        return Err(format!(
            "The replacement is {put} bytes, and a search takes one of {SEARCH_PUT} (SEARCH_PUT). Shorten it."
        ));
    }
    let how = How {
        literal: !query.regex,
        ignore_case: !query.case,
        word: query.word,
        multiline: false,
    };
    let matcher = matcher(std::slice::from_ref(&query.query), how).map_err(|why| {
        // The last line says what is wrong; those above draw the pattern as it was wrapped.
        let why = why.lines().next_back().unwrap_or_default();
        format!("Not a pattern: {}", why.trim_start_matches("error: "))
    })?;
    let (only, never) = (Names::parse(&query.include)?, Names::parse(&query.exclude)?);
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let mut files: Vec<PathBuf> = Vec::new();
    let walked = walk(&root, &[], &mut |path| {
        let name = path.strip_prefix(&root).unwrap_or(path);
        if (only.0.is_empty() || only.name(name)) && !never.name(name) {
            files.push(path.to_path_buf());
        }
        !stop()
    });
    if walked.refused {
        return Err("a home, a system folder or a key store is not searched as a whole; open a chat in a folder inside it".to_owned());
    }
    let first = after.is_none();
    let after = after.unwrap_or_default();
    let from = files.iter().position(|file| {
        let name = file.strip_prefix(&root).unwrap_or(file);
        name.to_str() == Some(after.path.as_str())
    });
    let left = match (first, from) {
        (true, _) => files.as_slice(),
        (false, Some(at)) => files.get(at..).unwrap_or_default(),
        // The file the last page ended in is gone, so what is left cannot be told from what was shown.
        (false, None) => return Ok(stopped()),
    };
    let asked = Asked {
        put: Put::of(query, &matcher),
        matcher,
        pattern: query.regex,
        gate: ReadGate::new(&CatastrophicContext::detect(&root)),
        drafts: drafts(home, &root),
        root: &root,
        after: &after,
    };
    let mut page = Page {
        files: Vec::new(),
        held: 0,
        after: after.clone(),
        spent: false,
    };
    let (mut full, mut resumed) = (false, None);
    // A page walks the whole folder, so it then reads for as long at least.
    let slice = SLICE.max(asked_at.elapsed());
    let began = Instant::now();
    for (at, batch) in left.chunks(BATCH).enumerate() {
        let next = batch.first().and_then(|file| asked.name(file));
        if let Some(next) = next.filter(|_| at > 0 && began.elapsed() > slice) {
            resumed = Some(next.to_owned());
            break;
        }
        let read = asked.read_all(batch, stop);
        if stop() {
            return Ok(stopped());
        }
        for (read, file) in read.into_iter().zip(batch) {
            let after = &mut page.after;
            let count = match read {
                Read::Unread => {
                    resumed = Some(asked.name(file).unwrap_or_default().to_owned());
                    break;
                }
                Read::None => continue,
                Read::Binary => &mut after.binary,
                Read::Large => &mut after.large,
                Read::Refused => &mut after.refused,
                Read::Text(file, long) => {
                    full = !page.take(file, &long);
                    if full {
                        break;
                    }
                    continue;
                }
            };
            *count = count.saturating_add(1);
        }
        if full || resumed.is_some() {
            break;
        }
    }
    let mut after = page.after;
    let listed = full && (page.spent || after.seen >= SEARCH_TOTAL);
    if let Some(path) = resumed {
        (after.path, after.line, full) = (path, 0, true);
    }
    let more = full && !listed;
    Ok(SearchResult {
        files: page.files,
        cut: match more {
            true => Vec::new(),
            false => left_out(&after, listed, page.spent, walked.stopped),
        },
        next: more.then_some(after),
        ms: u64::try_from(asked_at.elapsed().as_millis()).unwrap_or(u64::MAX),
        ..SearchResult::default()
    })
}

/// A row for each reason the whole answer is not everything.
fn left_out(after: &SearchAfter, listed: bool, spent: bool, unvisited: bool) -> Vec<String> {
    let files = |count: usize| match count {
        1 => "1 file".to_owned(),
        _ => format!("{count} files"),
    };
    let mut rows = Vec::new();
    if spent {
        rows.push(format!(
            "[… the first {} matches are listed, and there are more: matches and what they become are listed up to {} MiB (SEARCH_BYTES {SEARCH_BYTES} bytes); shorten the replacement, or replace these and search again]",
            after.seen,
            SEARCH_BYTES >> 20
        ));
    } else if listed {
        rows.push(format!(
            "[… the first {} matches are listed, and there are more (SEARCH_TOTAL {SEARCH_TOTAL}); narrow the search with In or Skip]",
            after.seen
        ));
    }
    if unvisited {
        rows.push("[… this folder has more files than one search visits; open a chat in a folder inside it]".to_owned());
    }
    if after.large > 0 {
        rows.push(format!(
            "[… {} over {} MiB not searched (MAX_DRAFT {MAX_DRAFT} bytes); use rg in a terminal for them]",
            files(after.large),
            MAX_DRAFT >> 20
        ));
    }
    if after.binary > 0 {
        rows.push(format!(
            "[… {} not UTF-8 text, so not searched; use rg -a in a terminal for them]",
            files(after.binary)
        ));
    }
    if after.long > 0 {
        rows.push(format!(
            "[… {} longer than a pattern is matched on, so not searched (PATTERN_LINE {PATTERN_LINE} bytes); turn the pattern off to search them]",
            match after.long {
                1 => "1 line".to_owned(),
                lines => format!("{lines} lines"),
            }
        ));
    }
    if after.refused > 0 {
        rows.push(format!(
            "[… {} could not be opened, so not searched; ls -l in a terminal shows who may read them]",
            files(after.refused)
        ));
    }
    rows
}
