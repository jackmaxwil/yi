//! Language help on one open file, the client side every app shares: [`Help`] says what to ask the
//! file's language server, and keeps what it said in place while the text moves on.

use std::ops::Range;
use std::sync::Arc;

use crate::acp_method::{AcpLspParams, AcpLspResult, LSP_CANCEL_METHOD, LSP_METHOD};
use crate::acp_method::{LspEdit, LspItem, LspSpan};
use crate::draft::{Splice, hash};
use crate::search::Finder;

mod change;
pub use change::rows;

/// Milliseconds typing rests before the file's problems are asked again, and an unready server is
/// left alone.
const REST: u64 = 500;
const AGAIN: u64 = 1_000;
/// A question about text the host had not read yet is asked again this soon, and twice as late
/// each time after, up to [`SLOWEST`]: a file the app never reads afresh is not asked for ever.
const CATCH_UP: u64 = 150;
const SLOWEST: u64 = 10_000;

/// What is asked of a file's language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Problems,
    /// Completions, and the character that opened them.
    Complete(Option<char>),
    /// The rest of a completion; `true` once it was taken, so its imports still land.
    Rest(String, bool),
    Signature(char),
    /// The types and names a server would write into the lines, for an app that draws them.
    Hints,
    /// Hover where the pointer rests: nothing found is no news.
    Point,
    Hover,
    Definition,
    References,
    Rename(String),
    /// Fixes for what is at the caret, and then the edits of the one picked.
    Fixes,
    Fix(String),
    /// The whole file, or the lines up to this byte.
    Format(Option<usize>),
    Outline,
    Symbols(String),
    /// The person's answer for this folder.
    Trust(bool),
}

impl Ask {
    fn operation(&self) -> &'static str {
        match self {
            Self::Problems => "diagnostics",
            Self::Complete(_) => "completion",
            Self::Rest(..) | Self::Fix(_) => "resolve",
            Self::Signature(_) => "signature",
            Self::Hints => "hints",
            Self::Hover | Self::Point => "hover",
            Self::Definition => "definition",
            Self::References => "references",
            Self::Rename(_) => "rename",
            Self::Fixes => "codeActions",
            Self::Format(_) => "format",
            Self::Outline => "outline",
            Self::Symbols(_) => "symbols",
            Self::Trust(_) => "trust",
        }
    }

    /// Whether a person waits for it; the rest is asked as they type and look.
    fn by_hand(&self) -> bool {
        !matches!(
            self,
            Self::Problems
                | Self::Complete(_)
                | Self::Rest(..)
                | Self::Signature(_)
                | Self::Hints
                | Self::Point
        )
    }

    /// What an empty answer means.
    fn none(&self) -> &'static str {
        match self {
            Self::Hover => "Nothing is known about this.",
            Self::Definition => "No definition found.",
            Self::References => "No references found.",
            Self::Rename(_) => "This cannot be renamed.",
            Self::Fixes | Self::Fix(_) => "No quick fix here.",
            Self::Format(_) => "Already formatted.",
            Self::Outline | Self::Symbols(_) => "No symbols found.",
            _ => "",
        }
    }
}

/// What a question asked by hand found, for the app to show or go to.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub ask: Ask,
    pub items: Vec<LspItem>,
    /// How many there were, when `items` holds fewer.
    pub total: Option<u64>,
}

/// Completions at the caret. Invariant: nothing is chosen until the person chooses, so a key that
/// ends a line or indents it keeps doing that.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    /// The byte the word being typed starts at.
    pub from: usize,
    pub chosen: Option<usize>,
    items: Vec<LspItem>,
    /// Which of `items` fit what is typed, the best first.
    rows: Vec<usize>,
    part: bool,
    /// The text the answer was about.
    over: Arc<str>,
}

impl Offer {
    pub fn rows(&self) -> impl Iterator<Item = &LspItem> {
        self.rows.iter().filter_map(|at| self.items.get(*at))
    }

    /// How many [`Offer::rows`] there are.
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// The server knows more than it sent: more letters bring them.
    pub fn part(&self) -> bool {
        self.part
    }

    fn picked(&self) -> Option<&LspItem> {
        self.items.get(*self.rows.get(self.chosen?)?)
    }

    fn fit(&mut self, word: &str) {
        let ranks = self.items.iter().enumerate().filter_map(|(at, item)| {
            let by = item.filter.as_deref().unwrap_or(&item.text);
            Some((rank(by, word)?, at))
        });
        let mut ranks: Vec<_> = ranks.collect();
        ranks.sort_unstable();
        self.rows = ranks.into_iter().map(|(_, at)| at).collect();
        self.chosen = None;
        // A list of one that is what stands there already offers nothing.
        if let [only] = self.rows.as_slice()
            && self.items.get(*only).is_some_and(|item| item.text == word)
        {
            self.rows.clear();
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Out {
    ticket: String,
    ask: Ask,
    /// The byte it was asked about, and the text that byte is in.
    at: usize,
    over: Arc<str>,
}

/// What to send: a method and its params.
pub type Sent = (&'static str, AcpLspParams);

/// One file's language help in one app. The app owns the text and passes it in.
#[derive(Debug, Clone, PartialEq)]
pub struct Help {
    path: String,
    /// Told apart from every other asker of the session, so a cancel ends only its own.
    who: String,
    text: Arc<str>,
    caret: usize,
    problems: Vec<(Range<usize>, LspItem)>,
    hints: Vec<(usize, String)>,
    /// The app draws hints: they are asked again whenever the problems are.
    draws_hints: bool,
    offer: Option<Offer>,
    signature: Option<LspItem>,
    card: Option<(usize, String)>,
    found: Option<Found>,
    change: Option<Finder>,
    /// Edits to the text that came after what they belong to was taken.
    late: Vec<(Range<usize>, String)>,
    state: String,
    note: Option<String>,
    server: Option<String>,
    trust: Option<String>,
    out: Vec<Out>,
    /// Asked at this time of the app's clock, about this byte.
    wants: Vec<(u64, Ask, usize)>,
    cancels: Vec<String>,
    serial: u64,
    /// Milliseconds before a question about text the host does not have is asked again.
    behind: u64,
    /// The host predates language help: nothing more is asked of it.
    older: bool,
}

impl Help {
    #[must_use]
    pub fn new(path: &str, who: &str) -> Self {
        Self {
            path: path.to_owned(),
            who: who.to_owned(),
            text: Arc::from(""),
            caret: 0,
            problems: Vec::new(),
            hints: Vec::new(),
            draws_hints: false,
            offer: None,
            signature: None,
            card: None,
            found: None,
            change: None,
            late: Vec::new(),
            state: String::new(),
            note: None,
            server: None,
            trust: None,
            out: Vec::new(),
            wants: Vec::new(),
            cancels: Vec::new(),
            serial: 0,
            behind: CATCH_UP,
            older: false,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The text everything here is placed in.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The byte a line and column name, both from 1.
    pub fn byte(&self, line: u32, col: u32) -> usize {
        Lines::of(&self.text).byte(line, col)
    }

    /// The problems by the bytes of the text they stand at.
    pub fn problems(&self) -> &[(Range<usize>, LspItem)] {
        &self.problems
    }

    /// Words a server would write into the lines, by the byte they stand before.
    pub fn hints(&self) -> &[(usize, String)] {
        &self.hints
    }

    /// Completions to show, none while nothing fits.
    pub fn offer(&self) -> Option<&Offer> {
        self.offer.as_ref().filter(|offer| !offer.rows.is_empty())
    }

    /// The call being typed, the part typed next in its `mark`.
    pub fn signature(&self) -> Option<&LspItem> {
        self.signature.as_ref()
    }

    /// What hover said, and the byte it was asked about.
    pub fn card(&self) -> Option<(usize, &str)> {
        self.card.as_ref().map(|(at, said)| (*at, said.as_str()))
    }

    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    /// Why there is no help, or what it lacks, in words; nothing while it works in full.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// `ready`, or why there is no help, as the host names it; empty before its first answer.
    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn ready(&self) -> bool {
        self.state == "ready"
    }

    /// Nobody has said yet whether this folder's own code may run.
    pub fn asks_trust(&self) -> bool {
        self.trust.as_deref() == Some("unasked") && matches!(&*self.state, "ready" | "starting")
    }

    pub fn waiting(&self) -> bool {
        self.out.iter().any(|out| out.ask.by_hand())
            || self.wants.iter().any(|(_, ask, _)| ask.by_hand())
    }

    /// What a question by hand found, left for whoever takes it.
    pub fn finding(&self) -> Option<&Found> {
        self.found.as_ref()
    }

    pub fn found(&mut self) -> Option<Found> {
        self.found.take()
    }

    /// The edits of an answer that changes this file and no other, once: they are made as they
    /// come. One that reaches other files is left in [`Help::finding`].
    pub fn own_edits(&mut self) -> Option<Vec<LspEdit>> {
        let found = self.found.as_ref()?;
        let edits = found.items.iter().flat_map(|item| &item.edits);
        let makes = matches!(found.ask, Ask::Fix(_) | Ask::Format(_) | Ask::Rename(_));
        if !makes || edits.clone().any(|edit| edit.path != self.path) {
            return None;
        }
        let edits = edits.cloned().collect();
        self.found = None;
        Some(edits)
    }

    /// The file is on screen with this text: its problems are asked.
    pub fn look(&mut self, text: &str, now: u64) {
        self.moved(text);
        self.want(Ask::Problems, 0, now);
    }

    /// The connection or the worker started over: what was out is lost.
    pub fn again(&mut self, now: u64) {
        self.out.clear();
        self.lose_change();
        self.older = false;
        self.want(Ask::Problems, 0, now);
    }

    /// The host says a server has something new, about one file or any.
    pub fn told(&mut self, path: Option<&str>, now: u64) {
        if path.is_none_or(|path| path == self.path) {
            self.want(Ask::Problems, 0, now);
        }
    }

    /// The text and the caret are now these: a key was pressed, or the caret moved.
    pub fn typed(&mut self, text: &str, caret: usize, now: u64) {
        let grew = text.len().checked_sub(self.text.len());
        let line = |text: &str, at: usize| text.get(..at).map(|head| head.matches('\n').count());
        let same_line = line(&self.text, self.caret) == line(text, caret);
        let changed = self.moved(text);
        if changed {
            self.want(Ask::Problems, 0, now.saturating_add(REST));
        }
        if !changed && caret == self.caret {
            return;
        }
        self.caret = caret;
        self.card = None;
        let head = text.get(..caret).unwrap_or_default();
        let from = word_start(head);
        let word = head.get(from..).unwrap_or_default();
        match &mut self.offer {
            Some(offer) if offer.from == from && changed => offer.fit(word),
            _ => self.offer = None,
        }
        if !same_line {
            self.signature = None;
        }
        // One character more, and the caret right after it: a key, not a paste or an undo.
        let key = head.chars().next_back();
        let key = key.filter(|key| changed && grew == Some(key.len_utf8()));
        let asked = |ask: &Ask| matches!(ask, Ask::Complete(_));
        let Some(key) = key else {
            // What was asked for another place would open here.
            if self.offer.is_none() {
                self.drop_asks(asked);
            }
            return;
        };
        let before = head.chars().rev().nth(1);
        match (before, key) {
            (_, '.') | (Some(':'), ':') | (Some('-'), '>') => {
                self.want(Ask::Complete(Some(key)), caret, now);
            }
            (_, '(' | ',') => self.want(Ask::Signature(key), caret, now),
            (_, ')') => {
                self.signature = None;
                self.drop_asks(|ask| matches!(ask, Ask::Signature(_)));
            }
            _ if in_word(key) && !word.starts_with(char::is_numeric) => {
                let whole = self.offer.as_ref().is_some_and(|offer| !offer.part);
                let same_word = |out: &Out| {
                    let head = out.over.get(..out.at).unwrap_or_default();
                    asked(&out.ask) && word_start(head) == from
                };
                if !whole && !self.out.iter().any(same_word) {
                    self.want(Ask::Complete(None), caret, now);
                }
            }
            _ => self.drop_asks(asked),
        }
    }

    /// A question asked by hand, about the byte `at`.
    pub fn ask(&mut self, ask: Ask, at: usize, now: u64) {
        self.draws_hints |= ask == Ask::Hints;
        if ask.by_hand() {
            // The symbols found stay while the next letter's are looked for.
            if !matches!(ask, Ask::Symbols(_)) {
                self.found = None;
            }
            self.drop_change();
            self.drop_asks(Ask::by_hand);
        }
        self.want(ask, at, now);
    }

    /// Milliseconds until [`Help::next`] has something to send.
    pub fn due(&self, now: u64) -> Option<u64> {
        if !self.cancels.is_empty() {
            return Some(0);
        }
        let due = self.wants.iter().map(|(due, ..)| due.saturating_sub(now));
        due.min()
    }

    /// What to send now, for the session `session`.
    pub fn next(&mut self, session: &str, now: u64) -> Vec<Sent> {
        let named = |ticket: String| AcpLspParams {
            session_id: session.to_owned(),
            ticket: Some(ticket),
            ..AcpLspParams::default()
        };
        let cancels = std::mem::take(&mut self.cancels).into_iter();
        let mut sent: Vec<Sent> = cancels.map(|one| (LSP_CANCEL_METHOD, named(one))).collect();
        let (due, later) =
            (std::mem::take(&mut self.wants).into_iter()).partition(|(due, ..)| *due <= now);
        self.wants = later;
        let due: Vec<(u64, Ask, usize)> = due;
        for (_, ask, at) in due {
            self.serial = self.serial.saturating_add(1);
            let ticket = format!("{}-{}", self.who, self.serial);
            sent.push((LSP_METHOD, self.params(&ask, at, named(ticket.clone()))));
            let over = Arc::clone(&self.text);
            self.out.push(Out {
                ticket,
                ask,
                at,
                over,
            });
        }
        sent
    }

    fn params(&self, ask: &Ask, at: usize, named: AcpLspParams) -> AcpLspParams {
        let (line, col) = place(&self.text, at);
        let whole = matches!(
            ask,
            Ask::Problems | Ask::Hints | Ask::Outline | Ask::Format(None)
        );
        let end = match ask {
            Ask::Format(Some(end)) => Some(place(&self.text, *end)),
            _ => None,
        };
        AcpLspParams {
            operation: ask.operation().to_owned(),
            path: self.path.clone(),
            line: (!whole).then_some(line),
            col: (!whole).then_some(col),
            end_line: end.map(|(line, _)| line),
            end_col: end.map(|(_, col)| col),
            new_name: match ask {
                Ask::Rename(name) => Some(name.clone()),
                _ => None,
            },
            query: match ask {
                Ask::Complete(by) => by.map(String::from),
                Ask::Signature(by) => Some(by.to_string()),
                Ask::Symbols(query) => Some(query.clone()),
                _ => None,
            },
            id: match ask {
                Ask::Rest(id, _) | Ask::Fix(id) => Some(id.clone()),
                _ => None,
            },
            trusted: match ask {
                Ask::Trust(trusted) => Some(*trusted),
                _ => None,
            },
            // The rest of an item is asked by its id, and a folder has no text.
            over: (!matches!(ask, Ask::Rest(..) | Ask::Fix(_) | Ask::Trust(_)))
                .then(|| hash(self.text.as_bytes())),
            ..named
        }
    }

    /// No answer came for `ticket`: `why` it was refused, `for_good` when asking again is no use.
    pub fn refused(&mut self, ticket: &str, why: Option<String>, for_good: bool, now: u64) {
        let Some(out) = self.take(ticket) else {
            return;
        };
        self.older |= for_good;
        self.note = why.or_else(|| self.note.take());
        if self.older {
            self.wants.clear();
        } else if !for_good && matches!(out.ask, Ask::Problems) {
            self.want(Ask::Problems, 0, now.saturating_add(AGAIN));
        }
    }

    /// The answer to `ticket`; true when it changed what shows.
    pub fn answered(&mut self, ticket: &str, result: AcpLspResult, now: u64) -> bool {
        let Some(out) = self.take(ticket) else {
            return false;
        };
        self.trust = result.trust.clone().or_else(|| self.trust.take());
        match result.state.as_str() {
            "cancelled" => return false,
            "stale" => {
                self.catch_up(out, now);
                return false;
            }
            "starting" => {
                (self.state, self.note) = (result.state, result.note);
                self.again_at(out, now.saturating_add(AGAIN));
                return true;
            }
            "ready" => {}
            state => {
                // One question a working server cannot answer does not end its help.
                if out.ask == Ask::Problems || !self.ready() {
                    state.clone_into(&mut self.state);
                }
                self.note = result.note;
                return true;
            }
        }
        if let Ask::Trust(_) = out.ask {
            self.want(Ask::Problems, 0, now);
            return true;
        }
        (self.state, self.note) = (result.state, result.note);
        self.server = result.server.or_else(|| self.server.take());
        // Invariant: an answer about a text is read in that text, then moved with what was typed
        // since; one about a text this app never had is asked again.
        let about = hash(out.over.as_bytes());
        if result.hash.as_ref().is_some_and(|hash| *hash != about) && !result.items.is_empty() {
            self.catch_up(out, now);
            return false;
        }
        self.behind = CATCH_UP;
        let total = result.total;
        if out.ask == Ask::Problems && self.draws_hints {
            self.want(Ask::Hints, 0, now);
        }
        self.take_in(out, result.items, total);
        true
    }

    fn take_in(&mut self, out: Out, items: Vec<LspItem>, total: Option<u64>) {
        let lines = Lines::of(&out.over);
        let since = Splice::between(&out.over, &self.text);
        let still = *out.over == *self.text;
        match out.ask {
            Ask::Problems => {
                let placed = items.into_iter().filter_map(|item| {
                    let at = lines.bytes(item.at?);
                    Some((shifted(&at, &since)?, item))
                });
                self.problems = placed.collect();
            }
            Ask::Hints => {
                let placed = items.into_iter().filter_map(|item| {
                    let at = lines.bytes(item.at?).start;
                    Some((shifted(&(at..at), &since)?.start, item.text))
                });
                self.hints = placed.collect();
            }
            Ask::Complete(_) => {
                let from = word_start(out.over.get(..out.at).unwrap_or_default());
                let head = self.text.get(..self.caret).unwrap_or_default();
                let inside = since.at >= from && since.at <= self.caret;
                if word_start(head) != from || !(still || inside) {
                    return;
                }
                let part = total.is_some();
                let word = head.get(from..).unwrap_or_default().to_owned();
                let (rows, over) = (Vec::new(), out.over);
                let mut offer = Offer {
                    from,
                    chosen: None,
                    items,
                    rows,
                    part,
                    over,
                };
                offer.fit(&word);
                self.offer = Some(offer);
            }
            Ask::Rest(id, taken) => {
                let Some(item) = items.into_iter().next() else {
                    return;
                };
                if taken {
                    let more = item.edits.iter().skip(1);
                    let more = more.filter_map(|edit| {
                        Some((shifted(&lines.bytes(edit.at), &since)?, edit.put.clone()))
                    });
                    self.late = more.collect();
                } else if let Some(offer) = &mut self.offer {
                    let old = offer.items.iter_mut();
                    let mut old = old.filter(|old| old.id.as_ref() == Some(&id));
                    if let Some(old) = old.next() {
                        // Its own range is in the text the list was about.
                        let mut edits = std::mem::take(&mut old.edits);
                        edits.truncate(1);
                        edits.extend(item.edits.into_iter().skip(1));
                        *old = LspItem {
                            id: None,
                            edits,
                            ..item
                        };
                    }
                }
            }
            Ask::Signature(_) => {
                let best = items.iter().position(|item| item.preferred).unwrap_or(0);
                self.signature = items.into_iter().nth(best);
            }
            ask @ (Ask::Hover | Ask::Point) => {
                let said = items.into_iter().next().map(|item| item.text);
                match said.filter(|_| still) {
                    Some(said) => self.card = Some((out.at, said)),
                    None if ask == Ask::Hover => self.note = Some(ask.none().to_owned()),
                    None => {}
                }
            }
            ask => {
                let edits = matches!(
                    ask,
                    Ask::Rename(_) | Ask::Fixes | Ask::Fix(_) | Ask::Format(_)
                );
                self.found = None;
                if items.is_empty() {
                    self.note = Some(ask.none().to_owned());
                } else if edits && !still {
                    self.note = Some("The text changed meanwhile. Ask again.".to_owned());
                } else {
                    let found = Found { ask, items, total };
                    self.found = Some(found).filter(|found| !self.proposes(found));
                }
            }
        }
    }

    /// Chooses the next completion or, with `back`, the one before; past either end, none.
    pub fn choose(&mut self, back: bool, now: u64) {
        let Some(offer) = &mut self.offer else {
            return;
        };
        let last = offer.rows.len().checked_sub(1);
        offer.chosen = match (offer.chosen, back) {
            (None, false) => last.map(|_| 0),
            (None, true) => last,
            (Some(at), false) => at.checked_add(1).filter(|at| Some(*at) <= last),
            (Some(at), true) => at.checked_sub(1),
        };
        self.ask_rest(now);
    }

    /// Chooses the completion on row `row`.
    pub fn choose_row(&mut self, row: usize, now: u64) {
        if let Some(offer) = &mut self.offer {
            offer.chosen = Some(row).filter(|row| *row < offer.rows.len());
        }
        self.ask_rest(now);
    }

    fn ask_rest(&mut self, now: u64) {
        let picked = self.offer.as_ref().and_then(Offer::picked);
        let Some(id) = picked.and_then(|item| item.id.clone()) else {
            return;
        };
        self.drop_asks(|ask| matches!(ask, Ask::Rest(_, false)));
        let from = self.offer.as_ref().map_or(0, |offer| offer.from);
        self.want(Ask::Rest(id, false), from, now);
    }

    /// Takes the chosen completion: the text with it in place, and the caret after it.
    pub fn accept(&mut self, now: u64) -> Option<(String, usize)> {
        let offer = self.offer.take()?;
        let item = offer.picked()?.clone();
        let (main, more) = item.edits.split_first()?;
        let lines = Lines::of(&offer.over);
        let since = Splice::between(&offer.over, &self.text);
        // The word is replaced from where the server said to the caret, letters typed since too.
        let main_at = lines.bytes(main.at);
        let rest = offer.over.len().saturating_sub(main_at.end);
        let end = self.text.len().checked_sub(rest)?;
        let mut edits = vec![(main_at.start..end.max(main_at.start), main.put.clone())];
        edits.extend(
            more.iter().filter_map(|edit| {
                Some((shifted(&lines.bytes(edit.at), &since)?, edit.put.clone()))
            }),
        );
        let caret = main_at.start.saturating_add(main.put.len());
        for ask in (self.out.iter_mut().map(|out| &mut out.ask))
            .chain(self.wants.iter_mut().map(|(_, ask, _)| ask))
        {
            if let Ask::Rest(id, taken) = ask {
                *taken |= item.id.as_ref() == Some(id);
            }
        }
        let put = put(&self.text, &edits, caret, true)?;
        Some(self.made(put, now))
    }

    /// A change of its own making is no key: it must not open a list again.
    fn made(&mut self, put: (String, usize), now: u64) -> (String, usize) {
        self.moved(&put.0);
        self.caret = put.1;
        self.want(Ask::Problems, 0, now.saturating_add(REST));
        put
    }

    /// The text with the imports of a completion taken before they came, and the caret.
    pub fn late(&mut self, now: u64) -> Option<(String, usize)> {
        let edits = std::mem::take(&mut self.late);
        let put = put(&self.text, &edits, self.caret, false).filter(|_| !edits.is_empty())?;
        Some(self.made(put, now))
    }

    /// The text with `edits` to this file made, and where `caret` is in it then.
    pub fn with(&self, edits: &[LspEdit], caret: usize) -> Option<(String, usize)> {
        let lines = Lines::of(&self.text);
        let here = edits.iter().filter(|edit| edit.path == self.path);
        let here: Vec<_> = here
            .map(|edit| (lines.bytes(edit.at), edit.put.clone()))
            .collect();
        put(&self.text, &here, caret, false)
    }

    /// Closes what is open at the caret and what was found; false when nothing was.
    pub fn close(&mut self) -> bool {
        self.drop_asks(|ask| {
            matches!(
                ask,
                Ask::Complete(_)
                    | Ask::Signature(_)
                    | Ask::Hover
                    | Ask::Point
                    | Ask::Outline
                    | Ask::Symbols(_)
            )
        });
        let offer = self
            .offer
            .take()
            .is_some_and(|offer| !offer.rows.is_empty());
        let card = self.card.take().is_some();
        let found = self.found.take().is_some();
        offer | card | found | self.drop_change() | self.signature.take().is_some()
    }

    fn want(&mut self, ask: Ask, at: usize, due: u64) {
        // As a person types, only a server that runs is asked: a question hurries the words. One
        // that never says a file is clean stays at "starting", and completes all the same.
        let typed = matches!(ask, Ask::Complete(_) | Ask::Signature(_));
        if self.older || (typed && !matches!(&*self.state, "ready" | "starting")) {
            return;
        }
        let same = |old: &Ask| old.operation() == ask.operation();
        if ask == Ask::Problems
            && self
                .out
                .iter()
                .any(|out| out.ask == ask && out.over == self.text)
        {
            // The one out answers for this text; what comes after it is told of.
            return;
        }
        if !matches!(ask, Ask::Rest(..) | Ask::Problems) {
            self.drop_asks(same);
        }
        self.wants.retain(|(_, old, _)| *old != ask);
        self.wants.push((due, ask, at));
    }

    fn drop_asks(&mut self, which: impl Fn(&Ask) -> bool) {
        self.wants.retain(|(_, ask, _)| !which(ask));
        let (gone, left) = std::mem::take(&mut self.out)
            .into_iter()
            .partition(|out| which(&out.ask));
        self.out = left;
        let gone: Vec<Out> = gone;
        self.cancels.extend(gone.into_iter().map(|out| out.ticket));
    }

    fn take(&mut self, ticket: &str) -> Option<Out> {
        let at = self.out.iter().position(|out| out.ticket == ticket)?;
        Some(self.out.remove(at))
    }

    fn catch_up(&mut self, out: Out, now: u64) {
        self.again_at(out, now.saturating_add(self.behind));
        self.behind = self.behind.saturating_mul(2).min(SLOWEST);
    }

    /// Asks once more what `out` asked, where the place it asked about is now.
    fn again_at(&mut self, out: Out, due: u64) {
        let since = Splice::between(&out.over, &self.text);
        let at = match out.ask {
            Ask::Complete(_) | Ask::Signature(_) => Some(self.caret),
            _ => shifted(&(out.at..out.at), &since).map(|at| at.start),
        };
        if let Some(at) = at {
            self.want(out.ask, at, due);
        }
    }

    /// Takes the new text in, moving what stands on it; false when it is the same.
    fn moved(&mut self, text: &str) -> bool {
        if *self.text == *text {
            return false;
        }
        // Reading a long text through for every key costs a frame, so only for what stands on it.
        if !(self.problems.is_empty() && self.hints.is_empty()) {
            let splice = Splice::between(&self.text, text);
            for (at, item) in std::mem::take(&mut self.problems) {
                self.problems
                    .extend(shifted(&at, &splice).map(|at| (at, item)));
            }
            for (at, words) in std::mem::take(&mut self.hints) {
                let at = shifted(&(at..at), &splice);
                self.hints.extend(at.map(|at| (at.start, words)));
            }
        }
        self.text = Arc::from(text);
        self.behind = CATCH_UP;
        true
    }
}

/// Where `at` is after `splice`; none when the change went through it.
fn shifted(at: &Range<usize>, splice: &Splice) -> Option<Range<usize>> {
    let end = splice.at.saturating_add(splice.cut);
    if at.end <= splice.at {
        return Some(at.clone());
    }
    let moved = |byte: usize| {
        let after = byte.checked_sub(splice.cut)?;
        after.checked_add(splice.put.len())
    };
    (at.start >= end).then(|| Some(moved(at.start)?..moved(at.end)?))?
}

/// `text` with every edit made, all of them on the text as it was; none when two overlap. The
/// caret stands at the same word after them, or is already `placed` where the first edit puts it.
fn put(
    text: &str,
    edits: &[(Range<usize>, String)],
    caret: usize,
    placed: bool,
) -> Option<(String, usize)> {
    let first = edits.first().map(|(at, _)| at.start);
    let mut caret = caret;
    let mut sorted: Vec<&(Range<usize>, String)> = edits.iter().collect();
    sorted.sort_by_key(|(at, _)| (at.start, at.end));
    let (mut made, mut from) = (String::with_capacity(text.len()), 0_usize);
    let was = caret;
    for (at, new) in sorted {
        made.push_str(text.get(from..at.start)?);
        made.push_str(new);
        from = at.end;
        let before = if placed {
            Some(at.end) <= first && Some(at.start) != first
        } else {
            at.end <= was
        };
        if before {
            caret = caret.saturating_add(new.len()).saturating_sub(at.len());
        }
    }
    made.push_str(text.get(from..)?);
    let caret = caret.min(made.len());
    let caret = (0..=caret).rev().find(|at| made.is_char_boundary(*at))?;
    Some((made, caret))
}

/// Where each line of a text starts, for places counted in lines and characters.
struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn of(text: &'a str) -> Self {
        let starts = text.match_indices('\n').map(|(at, _)| at.saturating_add(1));
        let starts = std::iter::once(0).chain(starts).collect();
        Self { text, starts }
    }

    fn byte(&self, line: u32, col: u32) -> usize {
        let nth = |n: u32| usize::try_from(n).unwrap_or(usize::MAX).saturating_sub(1);
        let Some(start) = self.starts.get(nth(line)) else {
            return self.text.len();
        };
        let rest = self.text.get(*start..).unwrap_or_default();
        let rest = rest.split('\n').next().unwrap_or_default();
        let into = rest.char_indices().nth(nth(col));
        start.saturating_add(into.map_or(rest.len(), |(at, _)| at))
    }

    fn bytes(&self, span: LspSpan) -> Range<usize> {
        let start = self.byte(span.line, span.col);
        start..self.byte(span.end_line, span.end_col).max(start)
    }
}

/// The bytes of `text` a span names.
#[must_use]
pub fn bytes(text: &str, span: LspSpan) -> Range<usize> {
    Lines::of(text).bytes(span)
}

/// The line and column of a byte, both from 1, the column in characters.
#[must_use]
pub fn place(text: &str, at: usize) -> (u32, u32) {
    let head = text.get(..at).unwrap_or(text);
    let line = head.rsplit('\n').next().unwrap_or_default();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).saturating_add(1);
    (
        count(head.matches('\n').count()),
        count(line.chars().count()),
    )
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the word that ends `head` starts.
#[must_use]
pub fn word_start(head: &str) -> usize {
    let word = head.chars().rev().take_while(|c| in_word(*c));
    head.len().saturating_sub(word.map(char::len_utf8).sum())
}

/// The word `text` has at the byte `at`, or that ends there; empty when there is none.
#[must_use]
pub fn word(text: &str, at: usize) -> Range<usize> {
    let (head, tail) = text.split_at_checked(at).unwrap_or((text, ""));
    let rest = tail.chars().take_while(|c| in_word(*c));
    let end = head.len().saturating_add(rest.map(char::len_utf8).sum());
    word_start(head)..end
}

/// How well a completion fits what is typed, the best first: its start, its start in any case,
/// then its letters in order.
#[must_use]
pub fn rank(by: &str, typed: &str) -> Option<u8> {
    if by.starts_with(typed) {
        return Some(0);
    }
    let (by, typed) = (by.to_lowercase(), typed.to_lowercase());
    if by.starts_with(&typed) {
        return Some(1);
    }
    let mut letters = by.chars();
    (typed.chars())
        .all(|wanted| letters.any(|letter| letter == wanted))
        .then_some(2)
}
