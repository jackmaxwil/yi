//! Two texts of one file that both changed: the pieces a three-way merge cuts them into, the
//! answers a person gives, and the `_yi/settle` and `_yi/bring` verbs that carry them.

use std::collections::HashMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::draft::{Splice, hash};

pub const SETTLE_METHOD: &str = "_yi/settle";
pub const BRING_METHOD: &str = "_yi/bring";

/// Whose text a clash was settled with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Yours,
    Theirs,
    /// Yours first, then theirs.
    Both,
    /// Words the person typed.
    Own,
    #[serde(untagged)]
    Other(String),
}

/// Who changed a piece since the text both sides began from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum By {
    Yours,
    Theirs,
    /// Both sides made the same change.
    Both,
    Clash,
    #[serde(untagged)]
    Other(String),
}

/// One stretch of a file by each text it was merged from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Sides {
    pub was: String,
    pub yours: String,
    pub theirs: String,
}

/// A stretch of the merged text. `now` is what is saved; an open clash holds the person's own
/// text there. `sides` is absent where every text says `now`, and `by` where nobody changed it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub now: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<Sides>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<By>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Side>,
    /// The person said they write their own words for this open clash: the next typed settle it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
}

impl Piece {
    #[must_use]
    pub fn is_clash(&self) -> bool {
        self.by == Some(By::Clash)
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_clash() && self.answer.is_none()
    }

    fn sides(&self) -> Sides {
        self.sides.clone().unwrap_or_else(|| Sides {
            was: self.now.clone(),
            yours: self.now.clone(),
            theirs: self.now.clone(),
        })
    }

    fn typed(&mut self, now: String) {
        let mut sides = self.sides();
        if self.asks() {
            sides.yours.clone_from(&now);
        } else if self.is_clash() {
            (self.answer, self.own) = (Some(Side::Own), false);
        }
        (self.now, self.sides) = (now, Some(sides));
    }

    /// Whether words typed here are no answer: the clash is open and nobody said they would be one.
    fn asks(&self) -> bool {
        self.is_open() && !self.own
    }
}

/// The last line end in `text`.
fn end_of(text: &str) -> Option<&'static str> {
    let line = text
        .split_inclusive('\n')
        .rfind(|line| line.ends_with('\n'))?;
    Some(if line.ends_with("\r\n") { "\r\n" } else { "\n" })
}

/// Settles the clash at `at` with `side`; `own` is what the person typed for it. Their own words
/// with none typed yet leave it as it is until there are some.
pub fn settle(pieces: &mut [Piece], at: usize, side: Side, own: Option<String>) {
    let (before, rest) = pieces.split_at_mut(at.min(pieces.len()));
    let Some(piece) = rest.first_mut().filter(|piece| piece.is_clash()) else {
        return;
    };
    let Some(sides) = &piece.sides else { return };
    piece.own = side == Side::Own && own.is_none() && piece.is_open();
    if side == Side::Own && own.is_none() {
        return;
    }
    piece.now = match side {
        Side::Theirs => sides.theirs.clone(),
        Side::Both => {
            let ended = sides.yours.is_empty() || sides.yours.ends_with('\n');
            // Two last lines with no end of their own are joined by the one the lines above have.
            let near = before.iter().rev().find_map(|piece| end_of(&piece.now));
            let end = end_of(&sides.yours).or(near).or(end_of(&sides.theirs));
            let end = if ended { "" } else { end.unwrap_or("\n") };
            [&sides.yours, end, &sides.theirs].concat()
        }
        Side::Own => own.unwrap_or_default(),
        _ => sides.yours.clone(),
    };
    piece.answer = Some(side);
}

/// [`settle`]s the clash `id`; false, and nothing done, where it is gone or holds other words than
/// were seen. An app that does not say what it saw is told so of any words typed there.
pub fn pick(
    pieces: &mut [Piece],
    id: &str,
    side: Side,
    text: Option<String>,
    saw: Option<&str>,
) -> bool {
    let Some((at, piece)) = place(pieces, id).and_then(|at| Some((at, pieces.get(at)?))) else {
        return false;
    };
    let sides = piece.sides();
    let typed = piece.answer == Some(Side::Own)
        && ![String::new(), sides.yours, sides.theirs].contains(&piece.now);
    let other = saw.map_or(typed, |saw| hash(piece.now.as_bytes()) != saw);
    // To write one's own words next takes none away.
    if other && (side != Side::Own || text.is_some()) {
        return false;
    }
    settle(pieces, at, side, text);
    true
}

#[must_use]
pub fn text_of(pieces: &[Piece]) -> String {
    pieces.iter().map(|piece| piece.now.as_str()).collect()
}

#[must_use]
pub fn left(pieces: &[Piece]) -> usize {
    pieces.iter().filter(|piece| piece.is_open()).count()
}

/// A changed piece as a screen lists it; `lines` are the 0-based lines it takes in the merged text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot<'a> {
    pub piece: &'a Piece,
    pub sides: &'a Sides,
    pub lines: Range<usize>,
    /// The bytes of the merged text it takes.
    pub bytes: Range<usize>,
}

/// The pieces somebody changed, in order.
#[must_use]
pub fn spots(pieces: &[Piece]) -> Vec<Spot<'_>> {
    let (mut line, mut byte) = (0_usize, 0_usize);
    let mut spots: Vec<Spot<'_>> = Vec::new();
    for piece in pieces {
        let from = line;
        line = line.saturating_add(piece.now.matches('\n').count());
        let bytes = byte..byte.saturating_add(piece.now.len());
        byte = bytes.end;
        let part = !piece.now.is_empty() && !piece.now.ends_with('\n');
        let lines = from..line.saturating_add(usize::from(part));
        if let (Some(sides), Some(_)) = (&piece.sides, &piece.by) {
            spots.push(Spot {
                piece,
                sides,
                lines,
                bytes,
            });
        }
    }
    spots
}

/// Which of the clashes with its three texts `piece` is, and how many there are.
#[must_use]
pub fn twin(pieces: &[Piece], piece: &Piece) -> (usize, usize) {
    let twins = pieces
        .iter()
        .filter(|other| other.is_clash() && other.sides == piece.sides);
    let (mut nth, mut of) = (0_usize, 0_usize);
    let mut met = false;
    for other in twins {
        met |= std::ptr::eq(other, piece);
        nth = nth.saturating_add(usize::from(!met));
        of = of.saturating_add(1);
    }
    (nth, of)
}

fn texts_id(sides: &Sides) -> String {
    let Sides { was, yours, theirs } = sides;
    hash([was, "\0", yours, "\0", theirs].concat().as_bytes())
}

/// What names a clash in an ask: its texts and which of its twins it is, so an answer sent for one
/// that has moved since, or whose twins are fewer or more now, settles nothing.
#[must_use]
pub fn id_of(pieces: &[Piece], piece: &Piece) -> Option<String> {
    let texts = texts_id(piece.sides.as_ref().filter(|_| piece.is_clash())?);
    let (nth, of) = twin(pieces, piece);
    Some(format!("{texts}.{nth}.{of}"))
}

/// Where the clash an ask names is among `pieces`.
#[must_use]
pub fn place(pieces: &[Piece], id: &str) -> Option<usize> {
    let (texts, twin) = id.split_once('.')?;
    let (nth, of) = twin.split_once('.')?;
    let (nth, of) = (nth.parse::<usize>().ok()?, of.parse::<usize>().ok()?);
    let clashes = pieces
        .iter()
        .enumerate()
        .filter(|(_, piece)| piece.is_clash());
    let named = |piece: &Piece| piece.sides.as_ref().is_some_and(|s| texts_id(s) == texts);
    let twins: Vec<usize> = clashes
        .filter_map(|(at, piece)| named(piece).then_some(at))
        .collect();
    twins.get(nth).copied().filter(|_| twins.len() == of)
}

/// The pieces a change of `cut` bytes at `at` is in, each with where it begins; for words that cut
/// nothing, every one they stand in or beside.
fn touched(pieces: &[Piece], at: usize, cut: usize) -> Vec<(usize, usize)> {
    let end = at.saturating_add(cut);
    let mut from = 0_usize;
    let mut hit = Vec::new();
    for (n, piece) in pieces.iter().enumerate() {
        let to = from.saturating_add(piece.now.len());
        let over = match cut {
            0 => from <= at && at <= to,
            _ => from < end && at < to,
        };
        if over {
            hit.push((n, from));
        }
        from = to;
    }
    hit
}

/// Brings `pieces` up to the merged text as it was typed into. Words typed over several pieces
/// make them one, a clash still open where one of them was, so no question is answered by accident.
pub fn typed(pieces: &mut Vec<Piece>, text: &str) {
    let splice = Splice::between(&text_of(pieces), text);
    if splice.cut == 0 && splice.put.is_empty() {
        return;
    }
    let hit = touched(pieces, splice.at, splice.cut);
    if hit.is_empty() {
        *pieces = vec![Piece {
            now: text.to_owned(),
            ..Piece::default()
        }];
        return;
    }
    put(pieces, hit, splice);
}

/// Makes one edit of the merged text; false, and nothing done, where it is in an open clash: a
/// program that writes there answers a question only the person can.
pub fn edited(pieces: &mut Vec<Piece>, splice: Splice) -> bool {
    let open = |(n, _): &(usize, usize)| pieces.get(*n).is_some_and(Piece::is_open);
    let mut hit = touched(pieces, splice.at, splice.cut);
    if splice.cut == 0 {
        hit.retain(|piece| !open(piece));
    }
    if hit.is_empty() || hit.iter().any(open) {
        return false;
    }
    put(pieces, hit, splice);
    true
}

fn put(pieces: &mut Vec<Piece>, mut hit: Vec<(usize, usize)>, splice: Splice) {
    let Splice { at, cut, put } = splice;
    if cut == 0 {
        // Words put between two pieces go into the one being written, else beside a clash.
        let rank = |&&(n, _): &&(usize, usize)| match pieces.get(n) {
            Some(piece) if piece.own || piece.answer == Some(Side::Own) => 0,
            Some(piece) if !piece.is_clash() => 1,
            _ => 2,
        };
        hit = hit.iter().min_by_key(rank).copied().into_iter().collect();
    }
    let (Some(&(first, start)), Some(&(last, _))) = (hit.first(), hit.last()) else {
        return;
    };
    let whole = pieces.get(first..=last).unwrap_or_default();
    let splice = Splice {
        at: at.saturating_sub(start),
        cut,
        put,
    };
    let now = splice.apply(&text_of(whole)).unwrap_or_default();
    if first == last {
        return pieces.get_mut(first).into_iter().for_each(|piece| {
            piece.typed(now.clone());
        });
    }
    let whole = pieces.drain(first..=last).collect::<Vec<_>>();
    let open = whole.iter().any(Piece::asks);
    let clash = whole.iter().any(Piece::is_clash);
    let mut sides = Sides::default();
    for part in whole.iter().map(Piece::sides) {
        sides.was.push_str(&part.was);
        sides.yours.push_str(&part.yours);
        sides.theirs.push_str(&part.theirs);
    }
    if open {
        sides.yours.clone_from(&now);
    }
    let one = Piece {
        now,
        sides: Some(sides),
        by: clash.then_some(By::Clash),
        answer: (clash && !open).then_some(Side::Own),
        own: false,
    };
    pieces.insert(first, one);
}

/// A run of lines that differs between two texts, by its 0-based lines in each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The merge of two texts from the runs of lines `git diff` says each changed since `was`: runs
/// that overlap or touch are one piece, as `git merge-file --diff3` has it.
#[must_use]
pub fn merged(was: &str, yours: (&str, &[Hunk]), theirs: (&str, &[Hunk])) -> Vec<Piece> {
    let texts = [lines(was), lines(yours.0), lines(theirs.0)];
    let cut = |n: usize, at: &Range<usize>| -> String {
        let lines = texts.get(n).and_then(|lines| lines.get(at.clone()));
        lines.unwrap_or_default().concat()
    };
    let mut sides = [yours.1.iter().peekable(), theirs.1.iter().peekable()];
    let mut pieces = Vec::new();
    // How far each side has been read: the text both began from, then each side's own.
    let mut read = [0_usize; 3];
    let total = texts.first().map_or(0, Vec::len);
    loop {
        let next = sides
            .iter_mut()
            .filter_map(|side| side.peek().map(|h| h.old.start));
        let Some(start) = next.min() else { break };
        let same = start.saturating_sub(read[0]);
        push(&mut pieces, cut(0, &(read[0]..start)));
        read = read.map(|at| at.saturating_add(same));
        let mut end = start;
        let mut to = [read[1], read[2]];
        let mut grown = [0_usize; 2];
        let mut touched = [false; 2];
        loop {
            let mut any = false;
            for (n, side) in sides.iter_mut().enumerate() {
                while let Some(hunk) = side.next_if(|hunk| hunk.old.start <= end) {
                    any = true;
                    end = end.max(hunk.old.end);
                    if let (Some(touched), Some(to), Some(grown)) =
                        (touched.get_mut(n), to.get_mut(n), grown.get_mut(n))
                    {
                        (*touched, *to, *grown) = (true, hunk.new.end, hunk.old.end);
                    }
                }
            }
            if !any {
                break;
            }
        }
        // Past its last run, or with none here, a side has the lines the text both began from has.
        for n in [0_usize, 1] {
            let from = if touched.get(n) == Some(&true) {
                grown.get(n).copied().unwrap_or(start)
            } else {
                start
            };
            if let Some(to) = to.get_mut(n) {
                *to = to.saturating_add(end.saturating_sub(from));
            }
        }
        let texts = Sides {
            was: cut(0, &(start..end)),
            yours: cut(1, &(read[1]..to[0])),
            theirs: cut(2, &(read[2]..to[1])),
        };
        read = [end, to[0], to[1]];
        let by = match touched {
            [true, true] if texts.yours == texts.theirs => By::Both,
            [true, true] => By::Clash,
            [true, false] => By::Yours,
            _ => By::Theirs,
        };
        let now = match by {
            By::Theirs => texts.theirs.clone(),
            _ => texts.yours.clone(),
        };
        pieces.push(Piece {
            now,
            sides: Some(texts),
            by: Some(by),
            ..Piece::default()
        });
    }
    push(&mut pieces, cut(0, &(read[0]..total)));
    pieces
}

/// The two texts with nothing known of what they began from: every difference is a clash.
#[must_use]
pub fn compared(yours: &str, theirs: &str, hunks: &[Hunk]) -> Vec<Piece> {
    let (mine, other) = (lines(yours), lines(theirs));
    let cut = |text: &[&str], at: Range<usize>| text.get(at).unwrap_or_default().concat();
    let mut pieces = Vec::new();
    let mut read = 0_usize;
    for hunk in hunks {
        push(&mut pieces, cut(&mine, read..hunk.old.start));
        read = hunk.old.end;
        let now = cut(&mine, hunk.old.clone());
        let sides = Sides {
            was: String::new(),
            yours: now.clone(),
            theirs: cut(&other, hunk.new.clone()),
        };
        pieces.push(Piece {
            now,
            sides: Some(sides),
            by: Some(By::Clash),
            ..Piece::default()
        });
    }
    push(&mut pieces, cut(&mine, read..mine.len()));
    pieces
}

fn push(pieces: &mut Vec<Piece>, now: String) {
    if !now.is_empty() {
        pieces.push(Piece {
            now,
            ..Piece::default()
        });
    }
}

/// The merge to make again when their text moved: what it is made over and the person's side of
/// it, `folded` naming the settled clashes whose answer is now the person's own change.
#[must_use]
pub fn again(pieces: &[Piece], folded: &[usize]) -> (String, String) {
    let (mut was, mut mine) = (String::new(), String::new());
    for (n, piece) in pieces.iter().enumerate() {
        let sides = piece.sides();
        let asked = piece.is_clash() && !folded.contains(&n);
        was.push_str(if asked { &sides.was } else { &sides.theirs });
        mine.push_str(if asked { &sides.yours } else { &piece.now });
    }
    (was, mine)
}

/// Theirs, whole, as the pieces were cut from it.
#[must_use]
pub fn theirs_of(pieces: &[Piece]) -> String {
    let texts = pieces.iter().map(|piece| match &piece.sides {
        Some(sides) => sides.theirs.as_str(),
        None => piece.now.as_str(),
    });
    texts.collect()
}

/// Gives each clash of `new` the answer it had in `old`, where it has as many twins as it did: else
/// nobody can say which it is. The places in `old` of the answers no clash took are returned.
pub fn carry(old: &[Piece], new: &mut [Piece], folded: &[usize]) -> Vec<usize> {
    let asked = |(n, piece): &(usize, &Piece)| piece.is_clash() && !folded.contains(n);
    let mut was: HashMap<&Sides, Vec<usize>> = HashMap::new();
    for (n, piece) in old.iter().enumerate().filter(asked) {
        if let Some(sides) = &piece.sides {
            was.entry(sides).or_default().push(n);
        }
    }
    let mut now: HashMap<&Sides, Vec<usize>> = HashMap::new();
    for (n, piece) in new.iter().enumerate().filter(|(_, piece)| piece.is_clash()) {
        if let Some(sides) = &piece.sides {
            now.entry(sides).or_default().push(n);
        }
    }
    let (mut lost, mut found) = (Vec::new(), Vec::new());
    for (sides, was) in was {
        let now = now.get(sides).filter(|now| now.len() == was.len());
        let answered = |n: &usize| old.get(*n).is_some_and(|piece| !piece.is_open());
        match now {
            Some(now) => found.extend(was.into_iter().zip(now.iter().copied())),
            None => lost.extend(was.into_iter().filter(answered)),
        }
    }
    for (from, to) in found {
        if let (Some(from), Some(to)) = (old.get(from), new.get_mut(to)) {
            to.now.clone_from(&from.now);
            (to.answer, to.own) = (from.answer.clone(), from.own);
        }
    }
    lost.sort_unstable();
    lost
}

/// Trades the two sides, so a merge whose own side moved is made again as one whose other did.
pub fn flip(pieces: &mut [Piece]) {
    for piece in pieces {
        if let Some(sides) = &mut piece.sides {
            std::mem::swap(&mut sides.yours, &mut sides.theirs);
        }
        piece.by = piece.by.take().map(|by| match by {
            By::Yours => By::Theirs,
            By::Theirs => By::Yours,
            by => by,
        });
        piece.answer = piece.answer.take().map(|side| match side {
            Side::Yours => Side::Theirs,
            Side::Theirs => Side::Yours,
            side => side,
        });
        if let Some(sides) = piece.sides.as_ref().filter(|_| piece.is_open()) {
            piece.now.clone_from(&sides.yours);
        }
    }
}

/// `_yi/settle` params: the file, by the path `_yi/draft` takes, and what is asked of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettleParams {
    pub session_id: String,
    pub path: String,
    #[serde(flatten)]
    pub ask: SettleAsk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum SettleAsk {
    /// Merges the draft with the file it clashes with, or takes up a merge already begun and
    /// brings it up to the file as it is now. `again` throws every answer away first.
    Start {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        again: bool,
    },
    /// Settles the clash `id` with `side`; `text` is what was typed for [`Side::Own`], absent when
    /// it is typed into the draft next, which settles it then.
    Pick {
        id: String,
        side: Side,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// The hash of the words this answer is given over: the clash's, or all of the draft.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saw: Option<String>,
    },
}

/// The id a whole file is settled by, where its lines cannot be.
pub const WHOLE: &str = "file";

/// One side of a file that is settled whole: its bytes, null when the file is gone there, and
/// its text when it is text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A file one side of which is gone or not text: one of the two is taken whole.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whole {
    pub yours: Held,
    pub theirs: Held,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Side>,
}

/// `_yi/settle` result: the merged text in pieces, or a file settled whole; neither when nothing
/// clashes. The merged text is the file's draft, so `_yi/draft` shows, types into and saves it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettleResult {
    pub path: String,
    /// The hash of the draft's text, which the pieces make up.
    pub hash: String,
    #[serde(default)]
    pub pieces: Vec<Piece>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole: Option<Whole>,
    /// What both sides began from is not known, so every difference is asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown: bool,
    /// The file moved again since the last answer; the answers that still hold were kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    /// The ask named a clash that is not there now, or holds other words; nothing was done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// The branch being brought in, when that is where their text comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<String>,
    /// When each side was written, in unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yours_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs_at: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a draft keeps while its clashes are settled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settling {
    pub pieces: Vec<Piece>,
    /// The hash of the file the pieces were merged with.
    pub disk: Option<String>,
    /// The draft as it was before: its text, what it began from and that file's hash.
    pub mine: String,
    pub was: String,
    pub base: Option<String>,
    #[serde(default)]
    pub crlf: bool,
    #[serde(default)]
    pub unknown: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yours_at: Option<u64>,
    /// Set for a file of a git merge: the branch being brought in, and its time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<Merging>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merging {
    pub from: String,
    /// The line ends the merged file is written with.
    #[serde(default)]
    pub crlf: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// `_yi/bring` params: the project's main branch into the branch the session works on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BringParams {
    pub session_id: String,
    #[serde(flatten)]
    pub ask: BringAsk,
}

/// Invariant: only `Finish` writes the session's folder, by a fast-forward of git's own, so a merge
/// being settled is never seen there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum BringAsk {
    Look,
    Start,
    Finish,
    /// Ends a `Finish` whose git does not; every answer is kept.
    Stop,
    Abandon,
}

/// A file both branches changed; `left` counts the clashes in it still open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BringFile {
    pub path: String,
    pub left: usize,
}

/// `_yi/bring` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BringResult {
    /// The branch brought in, and the one it goes into.
    pub from: String,
    pub into: String,
    /// A merge is begun: `files` are what it asks, and none open means it can be finished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
    #[serde(default)]
    pub files: Vec<BringFile>,
    /// The session has no copy of its own: it works in the project folder itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub project: bool,
    /// Why nothing can be brought in now, and whether it is that work is not committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncommitted: bool,
    /// Git there is too old for this, and `refused` says so before anybody asks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old_git: bool,
    /// How the last ask went, in a person's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `<drafts>/<hash>/merge.json`: a merge being settled, from its commits and the tree git made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMerge {
    pub from: String,
    pub into: String,
    pub ours: String,
    pub theirs: String,
    /// git's merged tree; the clashing paths in it are replaced at the end.
    pub tree: String,
    pub files: Vec<MergeFile>,
    /// The merge commit, from just before the folder is moved to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A clashing path by its git mode and blob on each side. A `whole` one keeps its answer here;
/// any other is a draft.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeFile {
    pub path: String,
    pub was: Option<Blob>,
    pub yours: Option<Blob>,
    pub theirs: Option<Blob>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Side>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub mode: String,
    pub oid: String,
}
