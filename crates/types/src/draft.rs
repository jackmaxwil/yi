//! A person's unsaved edits to one file, kept by the host: the `_yi/draft` verb, its notice, the
//! stored shape, and [`Buffer`], the one client side every app types through.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::edits::FileEdits;

pub const DRAFT_METHOD: &str = "_yi/draft";
/// The session update sent when a draft or the file under it moved.
pub const DRAFT_CHANGED: &str = "_yi/draft_changed";

/// Bytes of the largest file a client edits; past it a file is shown and never typed into.
pub const MAX_DRAFT: usize = 2 << 20;

/// `_yi/draft` params: the session whose folder `path` is under, and what is asked of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftParams {
    pub session_id: String,
    pub path: String,
    #[serde(flatten)]
    pub ask: DraftAsk,
}

/// What is asked of a draft. Text is named by its hash, never by a count, so an ask sent twice
/// or against text the host no longer holds is seen for what it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum DraftAsk {
    /// The text to show: the draft where one is kept, else the file's.
    Open,
    /// The same text for a passing look: the file is not watched, so no notice of it follows.
    Peek,
    /// Replaces `cut` bytes at `at` of the text `over` with `put`; `hash` is the whole text then.
    /// `was` and `base` start a draft from a file that changed since this client opened it.
    Edit {
        at: usize,
        cut: usize,
        put: String,
        over: String,
        hash: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        was: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// Writes the draft whose text is `hash`, unless the file changed since the draft began.
    Save { hash: String },
    /// Keeps the draft over the file as it is now, named by `disk`; null for a file that is gone.
    Keep { disk: Option<String> },
    /// Throws away the draft whose text is `hash`; one that says more by now stays.
    Drop { hash: String },
}

/// `_yi/draft` result: how the file and its draft stand after the ask.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftResult {
    /// The path under the session's folder, however the ask spelled it.
    pub path: String,
    /// The hash of the text the host holds for the person.
    pub hash: String,
    /// The hash of the file's bytes the draft began from, and of its bytes now; null when gone.
    pub base: Option<String>,
    pub disk: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dirty: bool,
    /// The ask named text the host does not hold: nothing was done, and `text` is what it holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The text the draft began from, sent with `text` when a draft is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    /// The file's own text, sent with a draft the file changed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<String>,
    /// Why the file is shown and not edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<String>,
    /// The branch being brought in, when the draft is the file's part of a merge being settled:
    /// it is saved by finishing the merge, never by a save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/draft_changed`: the hashes [`DraftResult`] carries, so a client that made the change
/// reads its own echo and any other asks for the text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpDraftChanged {
    pub path: String,
    pub hash: String,
    pub disk: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A kept draft on disk: `text` over `was`, whose bytes in the file hashed to `base`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredDraft {
    pub file: String,
    pub base: Option<String>,
    pub was: String,
    pub text: String,
    /// Every line of the file ends `\r\n`; `was` and `text` hold `\n`, and a save puts it back.
    #[serde(default)]
    pub crlf: bool,
    /// The clashes being settled, whose pieces make up `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settling: Option<crate::settle::Settling>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Where the draft of `file` is kept. Invariant: named by the file's real path, so every session
/// and app that opens one file finds one draft.
#[must_use]
pub fn draft_file(home: &Path, file: &Path) -> PathBuf {
    let name = hash(file.as_os_str().as_encoded_bytes());
    home.join(".yi/drafts").join(name).join("draft.json")
}

#[must_use]
pub fn hash(bytes: &[u8]) -> String {
    crate::pairing::hex(&Sha256::digest(bytes))
}

/// The one replacement that turns a text into another: `cut` bytes at `at` become `put`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub at: usize,
    pub cut: usize,
    pub put: String,
}

impl Splice {
    #[must_use]
    pub fn between(old: &str, new: &str) -> Self {
        let same = |a: &mut dyn Iterator<Item = (char, char)>| -> usize {
            a.take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum()
        };
        let at = same(&mut old.chars().zip(new.chars()));
        let (old, new) = (
            old.get(at..).unwrap_or_default(),
            new.get(at..).unwrap_or_default(),
        );
        let tail = same(&mut old.chars().rev().zip(new.chars().rev()));
        let put = new.get(..new.len().saturating_sub(tail));
        Self {
            at,
            cut: old.len().saturating_sub(tail),
            put: put.unwrap_or_default().to_owned(),
        }
    }

    /// None when the bytes named are not whole characters of `text`.
    #[must_use]
    pub fn apply(&self, text: &str) -> Option<String> {
        let (head, tail) = (text.get(..self.at)?, text.get(self.end()?..)?);
        Some([head, &self.put, tail].concat())
    }

    fn end(&self) -> Option<usize> {
        self.at.checked_add(self.cut)
    }
}

/// `mine` and `theirs`, each typed over `last`, in one text that loses neither's words: where the
/// two overlap, both sides' whole lines stand one after the other.
#[must_use]
pub fn rebase(last: &str, theirs: &str, mine: &str) -> String {
    let (me, they) = (Splice::between(last, mine), Splice::between(last, theirs));
    if me == they || mine == last {
        return theirs.to_owned();
    }
    let they_end = they.at.saturating_add(they.cut);
    let me_end = me.at.saturating_add(me.cut);
    let moved = if me_end <= they.at {
        me
    } else if they_end <= me.at {
        let at = (me.at.saturating_sub(they.cut)).saturating_add(they.put.len());
        Splice { at, ..me }
    } else {
        let from = last.get(..me.at.min(they.at)).unwrap_or_default();
        let from = from.rfind('\n').map_or(0, |at| at.saturating_add(1));
        let rest = last.get(me_end.max(they_end)..).unwrap_or_default();
        let left = rest
            .find('\n')
            .map_or(0, |at| rest.len().saturating_sub(at));
        let lines = |side: &str| -> Option<String> {
            let end = side.len().checked_sub(left)?;
            side.get(from..end).map(str::to_owned)
        };
        let at = theirs.len().saturating_sub(left);
        let put = ["\n", &lines(mine).unwrap_or_default()].concat();
        Splice { at, cut: 0, put }
    };
    moved.apply(theirs).unwrap_or_else(|| mine.to_owned())
}

/// The 0-based lines of `now` that `was` does not have, as runs: what an editor marks as changed.
/// Lines found once in both texts pin them together, and equal neighbours join their pin.
#[must_use]
pub fn changed_lines(was: &str, now: &str) -> Vec<std::ops::Range<usize>> {
    let old: Vec<&str> = was.split('\n').collect();
    let new: Vec<&str> = now.split('\n').collect();
    line_changes(&old, &new).1
}

/// Whether the text changed and its changed-line runs, with the current text held as lines.
#[must_use]
pub fn changed_text_lines(was: &str, now: &[String]) -> (bool, Vec<std::ops::Range<usize>>) {
    let old: Vec<&str> = was.split('\n').collect();
    let new: Vec<&str> = now.iter().map(String::as_str).collect();
    line_changes(&old, &new)
}

/// Compares the saved and current lines without rebuilding either line index.
#[must_use]
pub fn changed_cached_lines(was: &[String], now: &[String]) -> (bool, Vec<std::ops::Range<usize>>) {
    line_changes(was, now)
}

fn line_changes<T: AsRef<str> + PartialEq>(
    old: &[T],
    new: &[T],
) -> (bool, Vec<std::ops::Range<usize>>) {
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    let mut parts = vec![(0_usize, old, new)];
    while let Some((mut above, mut old, mut new)) = parts.pop() {
        let (head, tail) = crate::diff::changed_edges(old, new);
        (old, new) = (old.split_at(head).1, new.split_at(head).1);
        above = above.saturating_add(head);
        old = old.split_at(old.len().saturating_sub(tail)).0;
        new = new.split_at(new.len().saturating_sub(tail)).0;
        if let Some((a, b)) = agree(old, new) {
            let ((old, old_rest), (new, new_rest)) = (old.split_at(a), new.split_at(b));
            parts.push((above.saturating_add(b), old_rest, new_rest));
            parts.push((above, old, new));
            continue;
        }
        for at in unpinned(old, new) {
            let line = above.saturating_add(at);
            match runs.last_mut() {
                Some(run) if run.end == line => run.end = line.saturating_add(1),
                _ => runs.push(line..line.saturating_add(1)),
            }
        }
    }
    (old != new, runs)
}

/// The fewest lines in a row that are the same on purpose.
const STRETCH: usize = 32;
/// How far from its place in the other text a line is looked for.
const REACH: usize = 1_024;

/// A line inside a long stretch both texts share, so what is above it and below it is compared
/// alone. Incident: a table of every line between two edits far apart took 16 ms a key.
fn agree<T: AsRef<str> + PartialEq>(old: &[T], new: &[T]) -> Option<(usize, usize)> {
    if old.len().min(new.len()) < 2 * STRETCH {
        return None;
    }
    // With all that was put in or taken out below a line, it is as far from the top as it was; with
    // all of it above, as far from the end.
    let from_end = |b: usize| old.len().saturating_add(b).checked_sub(new.len());
    let eighths = [4, 2, 6, 1, 3, 5, 7].map(|part| (new.len() / 8).saturating_mul(part));
    let mut tried = eighths.into_iter().flat_map(|at| (at..).step_by(4).take(4));
    tried.find_map(|b| {
        let line = new.get(b)?;
        let near = [Some(b), from_end(b)].into_iter().flatten();
        let near =
            near.flat_map(|a| (0..REACH).flat_map(move |n| [a.checked_sub(n), a.checked_add(n)]));
        let there = near.flatten().filter(|a| old.get(*a) == Some(line));
        there
            .take(8)
            .find(|a| {
                let ((above, below), (new_above, new_below)) = (old.split_at(*a), new.split_at(b));
                let up = above.iter().rev().zip(new_above.iter().rev());
                let up = up.take(STRETCH).take_while(|(a, b)| a == b).count();
                let down = below.iter().zip(new_below).take(STRETCH);
                up.saturating_add(down.take_while(|(a, b)| a == b).count()) >= STRETCH
            })
            .map(|a| (a, b))
    })
}

/// The lines of `new` that no line found once in both texts pins to one of `old`.
fn unpinned<T: AsRef<str> + PartialEq>(old: &[T], new: &[T]) -> Vec<usize> {
    use std::collections::HashMap;
    let same = |a: usize, b: usize| old.get(a).is_some_and(|line| new.get(b) == Some(line));
    // Each line's place in either text; `None` once it is seen there twice.
    let mut places: HashMap<&str, [Option<Option<usize>>; 2]> = HashMap::new();
    for (side, lines) in [(0, old), (1, new)] {
        for (at, line) in lines.iter().enumerate() {
            if let Some(place) = places.entry(line.as_ref()).or_default().get_mut(side) {
                *place = Some(place.is_none().then_some(at));
            }
        }
    }
    let mut pins: Vec<(usize, usize)> = (places.into_values())
        .filter_map(|[a, b]| Some((b??, a??)))
        .collect();
    pins.sort_unstable();
    // The longest run of pins in order in both texts, by patience sorting.
    let mut piles: Vec<usize> = Vec::new();
    let mut under: Vec<Option<usize>> = Vec::with_capacity(pins.len());
    let of = |pin: usize| pins.get(pin).map(|(_, a)| *a);
    for pin in 0..pins.len() {
        let pile = piles.partition_point(|top| of(*top) < of(pin));
        under.push(
            pile.checked_sub(1)
                .and_then(|left| piles.get(left).copied()),
        );
        match piles.get_mut(pile) {
            Some(top) => *top = pin,
            None => piles.push(pin),
        }
    }
    let mut kept = vec![false; new.len()];
    let mut found = vec![false; old.len()];
    // Incident: a line put in beside one like it was joined to the same old line, and not marked.
    let mut keep = |a: usize, b: usize| match (found.get_mut(a), kept.get_mut(b)) {
        (Some(found @ false), Some(kept @ false)) => {
            (*found, *kept) = (true, true);
            true
        }
        _ => false,
    };
    let mut next = piles.last().copied();
    while let Some(pin) = next {
        next = under.get(pin).copied().flatten();
        let Some(&(b, a)) = pins.get(pin) else { break };
        keep(a, b);
        // Invariant: a line already kept ends a walk, whose own walk went on past it; without that
        // every pin walks the whole text.
        (1..)
            .take_while(|n| a >= *n && b >= *n && same(a - n, b - n) && keep(a - n, b - n))
            .for_each(drop);
        (1..)
            .take_while(|n| same(a + n, b + n) && keep(a + n, b + n))
            .for_each(drop);
    }
    let kept = kept.iter().enumerate().filter(|(_, kept)| !**kept);
    kept.map(|(at, _)| at).collect()
}

/// What [`Buffer::settles_first`] keeps a timeline from.
pub const BACK: &str = "go back to a version";
/// Why a file that is not there is only shown.
pub const GONE: &str = "this file is gone";

/// The file as it stands beside a draft it changed under; `text` is none when it is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub disk: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Wishes {
    look: bool,
    save: bool,
    /// The file the person was shown as they chose theirs over it.
    keep: Option<Option<String>>,
    /// The hash of the text on screen as the person threw it away.
    discard: Option<String>,
}

/// What an answer changed for the app that asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answered {
    /// The text the app must now show in place of the one it holds.
    pub replace: Option<String>,
    /// The person asked for that text: it is an edit of theirs, and none was made elsewhere.
    pub own: bool,
    /// The host holds what was typed; it is safe.
    pub kept: bool,
    pub saved: bool,
    pub refused: Option<String>,
}

/// An app's side of one file being edited. Invariant: one ask is out at a time, so answers are
/// read against the text they were asked with; the app owns the text and passes it in as `now`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Buffer {
    /// The text the host last said it holds, and its hash.
    synced: String,
    hash: String,
    was: String,
    base: Option<String>,
    disk: Option<String>,
    out: Option<(DraftAsk, String)>,
    /// The hashes of edits whose answers were lost or errors: the host may hold any of them.
    unsure: Vec<String>,
    wishes: Wishes,
    /// The host had no draft and the file moved on: the next edit carries what this one began from.
    behind: bool,
    ready: bool,
    /// The host gave a text to edit once; until then what is on screen came from elsewhere.
    opened: bool,
    clash: Option<Clash>,
    read_only: Option<String>,
    merging: Option<String>,
    /// What takes back a change this app made another way, until its text is shown here.
    mine: Option<FileEdits>,
}

impl Buffer {
    /// A file not yet heard of: its first ask is [`DraftAsk::Open`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            wishes: Wishes {
                look: true,
                ..Wishes::default()
            },
            ..Self::default()
        }
    }

    /// Whether the host has said how the file stands; until then nothing may be typed.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.ready
    }

    #[must_use]
    pub fn read_only(&self) -> Option<&str> {
        self.read_only.as_deref()
    }

    #[must_use]
    pub fn dirty(&self, now: &str) -> bool {
        self.ready && self.read_only.is_none() && now != self.was
    }

    /// The clash the person has yet to settle; one whose answer is on its way is not theirs to
    /// settle, and comes back should the host refuse it.
    #[must_use]
    pub fn clash(&self) -> Option<&Clash> {
        let sent = self.out.as_ref().map(|(ask, _)| ask);
        let answered = self.wishes.keep.is_some()
            || self.wishes.discard.is_some()
            || matches!(sent, Some(DraftAsk::Keep { .. } | DraftAsk::Drop { .. }));
        self.clash.as_ref().filter(|_| !answered)
    }

    /// The branch being brought in, when this text is part of a merge.
    #[must_use]
    pub fn merging(&self) -> Option<&str> {
        self.merging.as_deref()
    }

    /// Why the text is not changed all over at once yet, for an older version of it, say: that would
    /// answer every open clash, and a merge's text is part of what it writes. `then` ends the words.
    #[must_use]
    pub fn settles_first(&self, then: &str) -> Option<String> {
        match (&self.merging, self.clash()) {
            (Some(from), _) => Some(format!(
                "{from} is being brought into this file. Finish that or abandon it, then {then}."
            )),
            (None, Some(_)) => Some(format!(
                "This file changed under your text. Settle that first, then {then}."
            )),
            (None, None) => None,
        }
    }

    /// The text the person's edits began from, which changed lines are marked against.
    #[must_use]
    pub fn was(&self) -> &str {
        &self.was
    }

    /// The hash of the file [`Self::was`] is the text of.
    #[must_use]
    pub fn base(&self) -> Option<&str> {
        self.base.as_deref()
    }

    /// Whether the host holds exactly `now` and nothing is owed either way: closing loses nothing.
    #[must_use]
    pub fn settled(&self, now: &str) -> bool {
        let held = self.read_only.is_some() || now == self.synced;
        self.ready && self.out.is_none() && self.wishes == Wishes::default() && held
    }

    /// Asks again how the file stands.
    pub fn look(&mut self) {
        self.wishes.look = true;
    }

    pub fn save(&mut self) {
        self.wishes.save = true;
    }

    /// Lets a file that is gone be typed into, so an older text of it goes back as a draft over
    /// nothing; true when it did. Any other reason a file is only shown stands.
    pub fn bring_back(&mut self) -> bool {
        let gone = self.ready && self.read_only.as_deref() == Some(GONE);
        if gone {
            (self.read_only, self.behind, self.opened) = (None, true, true);
            // The host holds nothing for it, whatever this side last showed.
            (self.synced, self.was, self.base) = Default::default();
        }
        gone
    }

    /// The person's answer to a clash: their text stays, over the file as they were shown it.
    pub fn keep_mine(&mut self) {
        self.wishes.keep = self.clash.as_ref().map(|clash| clash.disk.clone());
    }

    /// Throws the person's text, which is `now`, away for the file's; words typed before the host
    /// hears it take that back.
    pub fn take_theirs(&mut self, now: &str) {
        self.wishes.discard = Some(hash(now.as_bytes()));
    }

    /// Reads a notice; true when it says something this side did not know.
    pub fn told(&mut self, notice: &AcpDraftChanged) -> bool {
        let known = notice.disk == self.disk && notice.hash == self.hash;
        // A clash another app settled moves neither hash.
        self.wishes.look |= !known || self.clash.is_some();
        !known
    }

    /// The person changed the file another way in this app, and `undo` puts it back: the text it
    /// left is an edit of theirs when it is shown, and it is asked for now.
    pub fn mine(&mut self, undo: &FileEdits) {
        if undo.hash.as_ref() != Some(&self.hash) {
            self.mine = Some(undo.clone());
            self.wishes.look = true;
        }
    }

    /// The next ask to send, if any; `now` is the text on screen.
    pub fn next(&mut self, now: &str) -> Option<DraftAsk> {
        if self.out.is_some() {
            return None;
        }
        let edits = self.ready && self.read_only.is_none() && now != self.synced;
        let discard = self.wishes.discard.take();
        let ask = if discard.is_some_and(|text| text == hash(now.as_bytes())) {
            self.wishes = Wishes::default();
            let hash = self.hash.clone();
            DraftAsk::Drop { hash }
        } else if edits {
            let Splice { at, cut, put } = Splice::between(&self.synced, now);
            let began = std::mem::take(&mut self.behind);
            DraftAsk::Edit {
                at,
                cut,
                put,
                over: hash(self.synced.as_bytes()),
                hash: hash(now.as_bytes()),
                was: began.then(|| self.was.clone()),
                base: if began { self.base.clone() } else { None },
            }
        } else if let Some(disk) = self.wishes.keep.take() {
            DraftAsk::Keep { disk }
        } else if self.wishes.save {
            self.wishes.save = false;
            DraftAsk::Save {
                hash: hash(now.as_bytes()),
            }
        } else if self.wishes.look {
            self.wishes.look = false;
            DraftAsk::Open
        } else {
            return None;
        };
        self.out = Some((ask.clone(), now.to_owned()));
        Some(ask)
    }

    /// The connection dropped the ask: what was typed is sent again, and the file is looked at.
    pub fn lost(&mut self) {
        let Some((ask, sent)) = self.out.take() else {
            return;
        };
        match ask {
            DraftAsk::Save { .. } => self.wishes.save = true,
            DraftAsk::Keep { disk } => self.wishes.keep = Some(disk),
            DraftAsk::Edit { was, hash, .. } => self.doubt(was.is_some(), hash),
            DraftAsk::Drop { .. } => self.wishes.discard = Some(hash(sent.as_bytes())),
            DraftAsk::Open | DraftAsk::Peek => {}
        }
        self.wishes.look = true;
    }

    fn doubt(&mut self, began: bool, hash: String) {
        self.behind |= began;
        if !self.unsure.contains(&hash) {
            self.unsure.push(hash);
        }
    }

    /// Reads the answer to the ask that is out; `now` is the text on screen as it comes.
    pub fn answered(&mut self, answer: Result<DraftResult, String>, now: &str) -> Answered {
        let Some((ask, sent)) = self.out.take() else {
            return Answered::default();
        };
        let result = match answer {
            Ok(result) => result,
            Err(why) => {
                if self.ready {
                    if let DraftAsk::Edit { was, hash, .. } = ask {
                        self.doubt(was.is_some(), hash);
                    }
                } else {
                    self.read_only = Some(why.clone());
                    self.ready = true;
                }
                return Answered {
                    refused: Some(why),
                    ..Answered::default()
                };
            }
        };
        self.ready = true;
        // A file gone or grown too large under typed words leaves them on screen, still editable.
        if !self.opened || now == self.synced || result.read_only.is_none() {
            self.read_only.clone_from(&result.read_only);
        }
        (self.disk, self.hash) = (result.disk.clone(), result.hash);
        self.merging = result.merging;
        let shown = self.clash.take().filter(|clash| clash.disk == result.disk);
        if result.dirty && result.disk != result.base {
            let text = result.theirs.or_else(|| shown?.text);
            // The host sends the file's text only when asked for the whole; a new clash asks.
            self.wishes.look |= text.is_none() && result.disk.is_some();
            let disk = result.disk.clone();
            self.clash = Some(Clash { disk, text });
        }
        // Another app's words may have come with it, and then it is not all the person's.
        let ends = |text: &str| text.replace("\r\n", "\n");
        let mine = (self.mine).take_if(|undo| undo.hash.as_ref() == Some(&self.hash));
        let mine = mine.and_then(|undo| undo.made_in(result.text.as_deref()?));
        let own = mine.is_some_and(|before| ends(&before) == ends(&self.synced));
        let mut answered = Answered {
            own,
            ..Answered::default()
        };
        if self.read_only.is_some() {
            return answered;
        }
        let first = !std::mem::replace(&mut self.opened, true);
        let unsure = std::mem::take(&mut self.unsure).contains(&self.hash);
        let Some(text) = result.text else {
            // The host did the ask on the text sent: it holds that text now.
            self.base = result.base;
            answered.kept = matches!(ask, DraftAsk::Edit { .. });
            answered.saved = matches!(ask, DraftAsk::Save { .. }) && !result.dirty;
            if !result.dirty {
                self.was.clone_from(&sent);
            }
            self.synced = sent;
            return answered;
        };
        // The lost edit was made after all, so what is typed since is over it.
        if unsure {
            self.synced.clone_from(&text);
        }
        self.wishes.save |= result.stale && matches!(ask, DraftAsk::Save { .. });
        let dropped = !result.stale && matches!(ask, DraftAsk::Drop { .. });
        // The draft to be saved or kept is gone: what is on screen is all there is of it.
        let wanted = self.wishes.save || matches!(ask, DraftAsk::Keep { .. });
        let gone = wanted && !result.dirty && now != self.was;
        if dropped {
            let typed = rebase(&sent, &text, now);
            answered.replace = (typed != now).then_some(typed);
            answered.own = true;
        } else if first || (now == self.synced && !gone) {
            answered.replace = (text != now).then(|| text.clone());
        } else if !result.dirty {
            // Invariant: `was` and `base` stay what this side opened, so the host sees the file
            // moved under the draft and no save lands over it unseen.
            self.behind = result.disk != self.base;
            self.synced = text;
            return answered;
        } else {
            // Typed over a file that had changed: its lines are taken first, or they read as undone.
            let began = self.behind || matches!(ask, DraftAsk::Edit { was: Some(_), .. });
            let mine = (began && !unsure).then(|| rebase(&self.was, &self.synced, now));
            let merged = rebase(&self.synced, &text, mine.as_deref().unwrap_or(now));
            answered.replace = (merged != now).then_some(merged);
        }
        self.was = result.was.unwrap_or_else(|| text.clone());
        (self.base, self.synced, self.behind) = (result.base, text, false);
        answered
    }
}

#[cfg(test)]
mod tests {
    use super::changed_lines;

    /// Dies with a brace or blank line that was always there marked as the person's, an edit in one
    /// place marking all between it and the next, or a deletion marking its neighbours.
    #[test]
    fn only_the_lines_a_person_changed_are_marked() {
        let was = "use a;\n\nfn one() {\n    1\n}\n\nfn two() {\n    2\n}\n";
        let same: [std::ops::Range<usize>; 0] = [];
        assert_eq!(changed_lines(was, was), same);
        let both = was.replace("    1", "    10").replace("    2", "    20");
        assert_eq!(changed_lines(was, &both), [3..4, 7..8]);
        let grown = was.replace("fn two", "fn mid() {\n    // 日本\n}\n\nfn two");
        assert_eq!(changed_lines(was, &grown), std::slice::from_ref(&(6..10)));
        assert_eq!(changed_lines(was, &was.replace("    1\n", "")), same);
        assert_eq!(changed_lines("", "a\nb"), std::slice::from_ref(&(0..2)));
        assert_eq!(changed_lines("a\nb", ""), std::slice::from_ref(&(0..1)));
        let lines: Vec<String> = (0..50_000).map(|n| format!("line {n}")).collect();
        let long = lines.join("\n");
        let mut now = lines.clone();
        now.insert(49_000, "y".to_owned());
        now.remove(30_000);
        now.insert(7, "x".to_owned());
        assert_eq!(
            changed_lines(&long, &now.join("\n")),
            [7..8, 49_000..49_001]
        );
        // A block moved into the middle is what changed, not all it moved past.
        let mut now = lines.clone();
        let block: Vec<String> = now.drain(7..507).collect();
        now.splice(25_000..25_000, block);
        let moved = changed_lines(&long, &now.join("\n"));
        assert_eq!(moved, std::slice::from_ref(&(25_000..25_500)));
        for long in [63, 64, 65, 200] {
            let mut now = lines[..long].to_vec();
            for at in [0, long / 2, long - 1] {
                now[at].push('é');
            }
            let changed = changed_lines(&lines[..long].join("\n"), &now.join("\n"));
            assert_eq!(changed, [0..1, long / 2..long / 2 + 1, long - 1..long]);
        }
    }
}
