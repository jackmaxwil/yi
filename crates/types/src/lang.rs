//! Language help on one open file, the client side every app shares: [`Help`] says what to ask the
//! file's language server, and keeps what it said in place while the text moves on.

use std::ops::Range;
use std::sync::Arc;

use crate::acp_method::{AcpLspParams, AcpLspResult, LSP_CANCEL_METHOD, LSP_METHOD};
use crate::acp_method::{LspEdit, LspItem, LspSpan};
use crate::draft::{Splice, hash};
use crate::search::Finder;

mod ask;
mod change;
mod offer;
mod text;
pub use change::{SETTLE_FIRST, UNDER_TIMELINE, rows};
pub use offer::Offer;
use text::{Lines, call_at, in_word, put, shifted};
pub use text::{bytes, named, place, rank, word, word_start};

/// Milliseconds typing rests before the file's problems are asked again, and an unready server is
/// left alone.
const REST: u64 = 500;
const AGAIN: u64 = 1_000;
/// A question about text the host had not read yet is asked again this soon, and twice as late
/// each time after, up to [`SLOWEST`]: a file the app never reads afresh is not asked for ever.
const CATCH_UP: u64 = 150;
const SLOWEST: u64 = 10_000;
/// A server that has said nothing but "starting" for this long is called slow.
const PATIENT: u64 = 30_000;
const CHECKING: &str = "Still checking this file.";
const UNCHECKED: &str = "This file was not checked.";
pub const MOVED: &str = "The text changed meanwhile. Ask again.";

/// The one question about a folder, in every app's words.
pub const MAY_IT_RUN: &str = "Run this folder's code, such as build scripts, for more help?";

/// Under a change to several files, where a person looks for what a tick does.
pub const LEAVES_OUT: &str = "space leaves one out";
/// For a host that predates language help.
pub const OLDER: &str = "This host is older and has no language help. Update Yi there.";

/// What is asked of a file's language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Problems,
    /// Completions, and the character that opened them.
    Complete(Option<char>),
    /// The rest of a completion.
    Rest(String),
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
    /// Ends this folder's servers; the next question starts them again.
    Restart,
}

/// What a question asked by hand found, for the app to show or go to.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub ask: Ask,
    pub items: Vec<LspItem>,
    /// How many there were, when `items` holds fewer.
    pub total: Option<u64>,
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
    /// Where its lines start. Incident: counting them from the top for each of a thousand
    /// problems took longer than the next key.
    starts: Arc<[usize]>,
    caret: usize,
    problems: Vec<(Range<usize>, LspItem)>,
    /// How many problems there are, when the host sent fewer.
    all_problems: Option<u64>,
    /// The text the last answer about problems was about; none once a server had no answer.
    checked: Option<Arc<str>>,
    hints: Vec<(usize, String)>,
    /// The app draws hints: they are asked again whenever the problems are.
    draws_hints: bool,
    offer: Option<Offer>,
    /// The call being typed, by the byte it opens at.
    signature: Option<(usize, LspItem)>,
    card: Option<(usize, String)>,
    found: Option<Found>,
    change: Option<Finder>,
    /// Edits to the text that came after what they belong to was taken.
    late: Vec<(Range<usize>, String)>,
    /// Completions taken before the rest of them came, and where the words put in stand.
    taken: Vec<(String, Range<usize>)>,
    /// When the server was first said to be starting.
    starting: Option<u64>,
    state: String,
    note: Option<String>,
    /// What a person was refused, or that nothing was found: it stays until they do the next
    /// thing. Incident: the next problems, 200 ms later, took "Ask again" away unread.
    refusal: Option<String>,
    server: Option<String>,
    trust: Option<String>,
    lacks: Option<String>,
    out: Vec<Out>,
    /// Asked at this time of the app's clock, about this byte.
    wants: Vec<(u64, Ask, usize)>,
    cancels: Vec<String>,
    serial: u64,
    /// Milliseconds before a question about text the host does not have is asked again.
    behind: u64,
    /// The host predates language help: nothing more is asked of it.
    older: bool,
    /// Invariant: what a person asks for is sent now or not at all; none waits for a connection.
    offline: bool,
    /// The name a new one is being typed for, and where it is, none once it was typed through.
    renaming: Option<(Option<usize>, String)>,
    shut: Option<String>,
}

impl Help {
    #[must_use]
    pub fn new(path: &str, who: &str) -> Self {
        Self {
            path: path.to_owned(),
            who: who.to_owned(),
            text: Arc::from(""),
            starts: Arc::from([0]),
            caret: 0,
            problems: Vec::new(),
            all_problems: None,
            checked: None,
            hints: Vec::new(),
            draws_hints: false,
            offer: None,
            signature: None,
            card: None,
            found: None,
            change: None,
            late: Vec::new(),
            taken: Vec::new(),
            starting: None,
            state: String::new(),
            note: None,
            refusal: None,
            server: None,
            trust: None,
            lacks: None,
            out: Vec::new(),
            wants: Vec::new(),
            cancels: Vec::new(),
            serial: 0,
            behind: CATCH_UP,
            older: false,
            offline: false,
            renaming: None,
            shut: None,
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
        self.lines().byte(line, col)
    }

    /// The line and column of a byte, both from 1.
    pub fn place(&self, at: usize) -> (u32, u32) {
        self.lines().place(at)
    }

    fn lines(&self) -> Lines<'_> {
        Lines {
            text: &self.text,
            starts: Arc::clone(&self.starts),
        }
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
        self.signature.as_ref().map(|(_, item)| item)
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
        self.refusal.as_deref().or(self.note.as_deref())
    }

    /// Why what a person asked for was not done, until they do something else.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// `ready`, or why there is no help, as the host names it; empty before its first answer.
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Whether it can be asked. Incident: a server that worked longer over a saved file than one
    /// question waits took a phone's keys away.
    pub fn ready(&self) -> bool {
        self.state == "ready" || (self.state == "starting" && self.server.is_some())
    }

    /// The host predates language help.
    pub fn older(&self) -> bool {
        self.older
    }

    /// Nobody has said yet whether this folder's own code may run.
    pub fn asks_trust(&self) -> bool {
        self.trust.as_deref() == Some("unasked") && matches!(&*self.state, "ready" | "starting")
    }

    /// What the host's machine cannot keep the server from while the folder is not answered for.
    pub fn lacks(&self) -> Option<&str> {
        self.lacks.as_deref().filter(|_| self.asks_trust())
    }

    pub fn waiting(&self) -> bool {
        self.checking()
            || self.out.iter().any(|out| out.ask.by_hand())
            || self.wants.iter().any(|(_, ask, _)| ask.by_hand())
    }

    /// Makes a list of the file's problems, for an app with no room beside the lines.
    fn list_problems(&mut self) {
        let lines = self.lines();
        let place = |(at, item): &(Range<usize>, LspItem)| {
            let ((line, col), (end_line, end_col)) = (lines.place(at.start), lines.place(at.end));
            let at = LspSpan {
                line,
                col,
                end_line,
                end_col,
            };
            LspItem {
                path: self.path.clone(),
                at: Some(at),
                ..item.clone()
            }
        };
        let items: Vec<_> = self.problems.iter().map(place).collect();
        let none = self.no_problems().map(str::to_owned);
        self.close();
        self.refusal = none.filter(|_| items.is_empty());
        self.found = Some(items)
            .filter(|items| !items.is_empty())
            .map(|items| Found {
                ask: Ask::Problems,
                items,
                total: self.all_problems,
            });
    }

    /// Incident: "No problems" was said by a server that was starting, missing or had failed, or
    /// had yet to read what was just typed. Nothing here: the note says why.
    fn no_problems(&self) -> Option<&'static str> {
        if self.offline {
            return Some(Ask::Problems.unsent());
        }
        let mut asked =
            (self.out.iter().map(|out| &out.ask)).chain(self.wants.iter().map(|want| &want.1));
        let still = asked.any(|ask| *ask == Ask::Problems);
        let ready = self.state == "ready";
        match still {
            true if ready || self.note.is_none() => Some(CHECKING),
            false if ready && self.checked.as_ref() == Some(&self.text) => {
                Some(Ask::Problems.none())
            }
            false if self.note.is_none() => Some(UNCHECKED),
            _ => None,
        }
    }

    /// The person asked for the problems, and did nothing since, before they were known.
    fn checking(&self) -> bool {
        self.refusal.as_deref() == Some(CHECKING)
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

    /// The connection is gone, until [`Help::again`]. Incident: a format asked for meanwhile went
    /// out minutes later and changed a text nobody was formatting any more.
    pub fn dropped(&mut self) {
        self.offline = true;
        self.lose_asked();
        if self.checking() {
            self.refusal = self.no_problems().map(str::to_owned);
        }
    }

    /// The connection or the worker started over: what was out is lost.
    pub fn again(&mut self, now: u64) {
        self.offline = false;
        self.lose_asked();
        self.out.clear();
        self.starting = None;
        self.lose_change();
        self.older = false;
        self.want(Ask::Problems, 0, now);
    }

    /// The host says a server has something new, about one file or any.
    pub fn told(&mut self, path: Option<&str>, now: u64) {
        if path.is_none_or(|path| path == self.path) && !self.older {
            // Incident: news that came while they were asked was dropped, and the answer from
            // before it stayed: [`Help::next`] asks once more after that answer.
            self.wants.retain(|(_, ask, _)| *ask != Ask::Problems);
            self.wants.push((now, Ask::Problems, 0));
        }
    }

    /// Whether the problems of this very text are asked and not yet answered.
    fn asking(&self, ask: &Ask) -> bool {
        let same = |out: &Out| out.ask == *ask && out.over == self.text;
        *ask == Ask::Problems && self.out.iter().any(same)
    }

    /// The text and the caret are now these: a key was pressed, or the caret moved.
    pub fn typed(&mut self, text: &str, caret: usize, now: u64) {
        let grew = text.len().checked_sub(self.text.len());
        self.acted(text, caret);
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
            // Another app's words elsewhere leave the choice as it is.
            Some(offer) if offer.from == from && changed && offer.word == word => {}
            Some(offer) if offer.from == from && changed => offer.fit(word),
            _ => self.offer = None,
        }
        self.signature.take_if(|(at, _)| *at != call_at(head));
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
                let whole = self
                    .offer
                    .as_ref()
                    .is_some_and(|offer| offer.total.is_none());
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
        self.refusal.take_if(|_| ask.by_hand());
        if ask == Ask::Problems {
            return self.list_problems();
        }
        if self.offline && ask.by_hand() {
            self.refusal = Some(ask.unsent().to_owned());
            return self.renamed(&ask);
        }
        if self.refuses(&ask) {
            return;
        }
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
        let free = self.wants.iter().filter(|(_, ask, _)| !self.asking(ask));
        let due = free.map(|(due, ..)| due.saturating_sub(now));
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
        let (due, later) = (std::mem::take(&mut self.wants).into_iter())
            .partition(|(due, ask, _)| *due <= now && !self.asking(ask));
        self.wants = later;
        let due: Vec<(u64, Ask, usize)> = due;
        for (_, ask, at) in due {
            let at = match ask {
                Ask::Rename(_) => self.rename_at(),
                _ => Some(at),
            };
            let Some(at) = at else {
                self.lost(&ask);
                continue;
            };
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
        let (line, col) = self.place(at);
        let whole = matches!(
            ask,
            Ask::Problems | Ask::Hints | Ask::Outline | Ask::Format(None)
        );
        let end = match ask {
            Ask::Format(Some(end)) => Some(self.place(*end)),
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
            old_name: match (ask, &self.renaming) {
                (Ask::Rename(_), Some((_, name))) => Some(name.clone()),
                _ => None,
            },
            query: match ask {
                Ask::Complete(by) => by.map(String::from),
                Ask::Signature(by) => Some(by.to_string()),
                Ask::Symbols(query) => Some(query.clone()),
                _ => None,
            },
            id: match ask {
                Ask::Rest(id) | Ask::Fix(id) => Some(id.clone()),
                _ => None,
            },
            trusted: match ask {
                Ask::Trust(trusted) => Some(*trusted),
                _ => None,
            },
            // The rest of an item is asked by its id, and a folder has no text.
            over: (!matches!(
                ask,
                Ask::Rest(_) | Ask::Fix(_) | Ask::Trust(_) | Ask::Restart
            ))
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
        // A host's refusal ends in its class, `[refusal:lane]`, which is no word for a person.
        let why = why.map(|why| match crate::notice::class(&why) {
            Some((said, ..)) => said.trim_end().to_owned(),
            None => why,
        });
        let says = match out.ask.by_hand() && !self.older {
            true => &mut self.refusal,
            false => &mut self.note,
        };
        *says = why.or_else(|| says.take());
        self.renamed(&out.ask);
        // The note says why; the list is not waited for.
        self.refusal
            .take_if(|said| out.ask == Ask::Problems && said == CHECKING);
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
        let ask = out.ask.clone();
        let shows = self.read(out, result, now);
        self.renamed(&ask);
        if ask == Ask::Problems && self.checking() {
            self.list_problems();
        }
        shows
    }

    fn read(&mut self, out: Out, result: AcpLspResult, now: u64) -> bool {
        if result.trust.is_some() {
            (self.trust, self.lacks) = (result.trust, result.lacks);
        }
        match result.state.as_str() {
            "cancelled" => return false,
            "stale" => {
                self.catch_up(out, now);
                return false;
            }
            "starting" => {
                let waited = now.saturating_sub(*self.starting.get_or_insert(now));
                let slow = waited >= PATIENT;
                let again = if slow { SLOWEST } else { AGAIN };
                (self.state, self.note) = (result.state, result.note);
                if slow {
                    let said = self
                        .note
                        .as_deref()
                        .unwrap_or("The language server is starting");
                    let seconds = waited.checked_div(1000).unwrap_or_default();
                    let how = "Restart Language Servers starts it again.";
                    self.note = Some(format!("{said}: no answer for {seconds} s. {how}"));
                }
                self.again_at(out, now.saturating_add(again));
                return true;
            }
            "ready" => self.starting = None,
            // This one question has no answer; the server works.
            "unanswered" => {
                self.starting = None;
                let problems = out.ask == Ask::Problems;
                if problems {
                    "ready".clone_into(&mut self.state);
                    self.checked = None;
                }
                if out.ask.by_hand() {
                    self.refusal = result.note;
                } else if problems {
                    self.note = result.note;
                }
                if problems && self.draws_hints {
                    self.want(Ask::Hints, 0, now);
                }
                return true;
            }
            state => {
                self.starting = None;
                // One question a working server cannot answer does not end its help.
                if out.ask == Ask::Problems || !self.ready() {
                    state.clone_into(&mut self.state);
                }
                // Nobody stands for what a server that is gone said of the text.
                if out.ask == Ask::Problems {
                    (self.problems, self.all_problems) = (Vec::new(), None);
                    (self.hints, self.checked) = (Vec::new(), None);
                }
                // The next problems of one that still works would take the reason away.
                match out.ask.by_hand() && self.ready() {
                    true => self.refusal = result.note,
                    false => self.note = result.note,
                }
                return true;
            }
        }
        if matches!(out.ask, Ask::Trust(_) | Ask::Restart) {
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
        if out.ask == Ask::Problems {
            let same = result.hash.is_none_or(|hash| hash == about);
            self.checked = same.then(|| Arc::clone(&out.over));
        }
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
                self.all_problems = total;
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
                let word = head.get(from..).unwrap_or_default().to_owned();
                let mut offer = Offer {
                    from,
                    chosen: None,
                    items,
                    rows: Vec::new(),
                    word: String::new(),
                    total,
                    over: out.over,
                    at: out.at,
                    since: if still { Vec::new() } else { vec![since] },
                };
                offer.fit(&word);
                self.offer = Some(offer);
            }
            Ask::Rest(id) => {
                let Some(item) = items.into_iter().next() else {
                    return;
                };
                let taken = self.taken.iter().position(|(taken, _)| *taken == id);
                if let Some(taken) = taken {
                    self.taken.remove(taken);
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
                let head = |text: &str, at: usize| call_at(text.get(..at).unwrap_or_default());
                let at = head(&out.over, out.at);
                let at = shifted(&(at..at), &since).map(|at| at.start);
                // The caret may have left the call while its answer was on the way.
                let at = at.filter(|at| *at == head(&self.text, self.caret));
                self.signature = at.zip(items.into_iter().nth(best));
            }
            ask @ (Ask::Hover | Ask::Point) => {
                let said = items.into_iter().next().map(|item| item.text);
                match said.filter(|_| still) {
                    Some(said) => self.card = Some((out.at, said)),
                    None if ask == Ask::Hover => self.refusal = Some(ask.none().to_owned()),
                    None => {}
                }
            }
            ask if self.refuses(&ask) => self.found = None,
            ask => {
                self.found = None;
                if items.is_empty() {
                    self.refusal = Some(ask.none().to_owned());
                } else if ask.changes() && !still {
                    self.refusal = Some(MOVED.to_owned());
                } else {
                    let found = Found { ask, items, total };
                    self.found = Some(found).filter(|found| !self.proposes(found));
                }
            }
        }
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
        let lines = self.lines();
        let here = edits.iter().filter(|edit| edit.path == self.path);
        let here: Vec<_> = here
            .map(|edit| (lines.bytes(edit.at), edit.put.clone()))
            .collect();
        put(&self.text, &here, caret, false)
    }

    /// Closes what is open at the caret and what was found; false when nothing was.
    pub fn close(&mut self) -> bool {
        self.refusal = None;
        self.unnamed();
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
        if self.asking(&ask) {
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
        let (ask, at) = match out.ask {
            ask @ (Ask::Complete(_) | Ask::Signature(_)) => (ask, Some(self.caret)),
            ask => ask.after(out.at, &since),
        };
        match at {
            Some(at) => self.want(ask, at, due),
            None => self.lost(&ask),
        }
    }

    /// Takes the new text in, moving what stands on it; false when it is the same.
    fn moved(&mut self, text: &str) -> bool {
        if *self.text == *text {
            return false;
        }
        // Reading a long text through for every key costs a frame, so only for what stands on it.
        let stands = self.offer.is_some()
            || self.signature.is_some()
            || self.renaming.is_some()
            || self.wants.iter().any(|(_, ask, _)| ask.by_hand())
            || !(self.problems.is_empty() && self.hints.is_empty() && self.taken.is_empty());
        if stands {
            let splice = Splice::between(&self.text, text);
            let now = |byte: usize| Some(shifted(&(byte..byte), &splice)?.start);
            for (at, item) in std::mem::take(&mut self.problems) {
                self.problems
                    .extend(shifted(&at, &splice).map(|at| (at, item)));
            }
            for (at, words) in std::mem::take(&mut self.hints) {
                self.hints.extend(now(at).map(|at| (at, words)));
            }
            // One that was undone is cut through, and its imports are not put in after it.
            for (id, at) in std::mem::take(&mut self.taken) {
                self.taken.extend(shifted(&at, &splice).map(|at| (id, at)));
            }
            if let Some((at, _)) = &mut self.renaming {
                *at = at.and_then(now);
            }
            self.waiting_after(&splice);
            self.caret = now(self.caret).unwrap_or(self.caret);
            let call = self.signature.take();
            self.signature = call.and_then(|(at, item)| Some((now(at)?, item)));
            if let Some(mut offer) = self.offer.take()
                && let Some(from) = now(offer.from)
            {
                offer.from = from;
                offer.since.push(splice);
                self.offer = Some(offer);
            }
        }
        // These name places in the text that was: a fix picked from them now would miss.
        let placed = |found: &mut Found| matches!(found.ask, Ask::Fixes | Ask::Problems);
        self.found.take_if(placed);
        self.text = Arc::from(text);
        self.starts = Lines::of(text).starts;
        self.behind = CATCH_UP;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::text::COUNTED;
    use super::*;

    /// Dies with the lines of a file counted from its top for every problem in it, at every key.
    #[test]
    fn a_key_counts_the_lines_of_a_file_once() {
        let text = "let x = é;\n".repeat(10_000);
        let mut help = Help::new("a.rs", "app");
        help.look(&text, 0);
        let problem = |line| LspItem {
            at: Some(LspSpan {
                line,
                col: 9,
                end_line: line,
                end_col: 10,
            }),
            ..LspItem::default()
        };
        let sent = help.next("s", 0);
        let said = AcpLspResult {
            state: "ready".to_owned(),
            items: (1..=1_000).map(|n| problem(n * 10)).collect(),
            ..AcpLspResult::default()
        };
        let asked = sent.first().and_then(|(_, one)| one.ticket.clone());
        help.answered(&asked.unwrap_or_default(), said, 0);

        COUNTED.set(0);
        help.typed(&format!("a{text}"), 1, 10);
        let last = help.problems().last().map(|(at, _)| help.place(at.start));
        for (at, _) in help.problems() {
            help.place(at.start);
        }
        assert_eq!(last, Some((10_000, 9)));
        assert_eq!(COUNTED.get(), 1);
    }
}
