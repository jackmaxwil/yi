//! An app's side of one file being settled: which clash is on screen, what is said of each, and
//! the asks its keys and buttons make. The apps draw this and nothing they worked out themselves.

use crate::draft::hash;
use crate::settle::{
    BringFile, By, Held, Piece, SettleAsk, SettleResult, Side, Spot, WHOLE, Whole, id_of, left,
    spots, twin,
};

/// Whose the other text is, as it is named beside "Yours".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Whose {
    Yi,
    /// Something else wrote the file.
    #[default]
    File,
    /// The branch being brought in.
    Branch(String),
}

impl Whose {
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Yi => "Yi's".to_owned(),
            Self::File => "The file's".to_owned(),
            Self::Branch(name) => format!("{name}'s"),
        }
    }

    fn who(&self) -> String {
        match self {
            Self::Yi => "Yi".to_owned(),
            Self::File => "the file".to_owned(),
            Self::Branch(name) => name.clone(),
        }
    }
}

/// Invariant: the pieces shown are the host's, brought up to what was typed since by the rule the
/// host itself follows, so a clash's id means the same clash on both ends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    result: SettleResult,
    whose: Whose,
    /// The clash on screen, by its place among the clashes.
    at: usize,
    /// The other text moved since the person last answered.
    moved: bool,
}

/// Said of a key or a button that settles by line, over a file that is settled whole.
pub const NOT_BY_LINE: &str = "This file is not settled by line: keep yours or take the other.";

/// Asked before a merge is given up. Another app may have begun to write the files by then.
pub const STOP: &str = "Stop settling? Answers are dropped, unless Yi is writing the files already: it then says what was written.";

/// Said when Ask Yi finds words waiting in the chat, which it never writes over.
pub const CHAT_FULL: &str =
    "The chat has words waiting already. Send or clear them, then ask again.";

impl Screen {
    #[must_use]
    pub fn new(result: SettleResult, whose: Whose) -> Self {
        let whose = match &result.merging {
            Some(from) => Whose::Branch(from.clone()),
            None => whose,
        };
        let mut screen = Self {
            moved: result.moved,
            result,
            whose,
            at: 0,
        };
        screen.next_open();
        screen
    }

    /// Takes a newer answer, keeping the clash on screen; one just settled gives way to the next
    /// still open.
    pub fn take(&mut self, result: SettleResult) {
        let shown = self.shown();
        let open = shown.as_ref().is_some_and(|spot| spot.piece.is_open());
        let was = shown.map(|spot| {
            let twin = twin(&self.result.pieces, spot.piece);
            (spot.sides.clone(), twin)
        });
        self.moved |= result.moved;
        self.result = result;
        let clashes = self.clashes();
        let same = was.and_then(|(sides, (nth, of))| {
            let twins = clashes.iter().enumerate();
            let twins = twins.filter(|(_, spot)| *spot.sides == sides);
            let twins: Vec<usize> = twins.map(|(at, _)| at).collect();
            twins.get(nth).copied().filter(|_| twins.len() == of)
        });
        let settled = |at: usize| clashes.get(at).is_some_and(|spot| !spot.piece.is_open());
        let answered = open && same.is_some_and(settled);
        self.at = same.unwrap_or_else(|| self.at.min(clashes.len().saturating_sub(1)));
        if answered || same.is_none() {
            self.next_open();
        }
    }

    #[must_use]
    pub fn whose(&self) -> &Whose {
        &self.whose
    }

    #[must_use]
    pub fn result(&self) -> &SettleResult {
        &self.result
    }

    #[must_use]
    pub fn pieces(&self) -> &[Piece] {
        &self.result.pieces
    }

    #[must_use]
    pub fn whole(&self) -> Option<&Whole> {
        self.result.whole.as_ref()
    }

    #[must_use]
    pub fn clashes(&self) -> Vec<Spot<'_>> {
        let mut spots = spots(&self.result.pieces);
        spots.retain(|spot| spot.piece.is_clash());
        spots
    }

    #[must_use]
    pub fn at(&self) -> usize {
        self.at
    }

    #[must_use]
    pub fn shown(&self) -> Option<Spot<'_>> {
        self.clashes().into_iter().nth(self.at)
    }

    /// The clashes still open; a file settled whole is one.
    #[must_use]
    pub fn left(&self) -> usize {
        match &self.result.whole {
            Some(whole) => usize::from(whole.answer.is_none()),
            None => left(&self.result.pieces),
        }
    }

    fn total(&self) -> usize {
        match self.result.whole {
            Some(_) => 1,
            None => self.clashes().len(),
        }
    }

    /// Moves to the clash `by` places on, stopping at either end.
    pub fn step(&mut self, by: isize) {
        let last = self.clashes().len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(by).min(last);
    }

    pub fn go(&mut self, at: usize) {
        self.at = at.min(self.clashes().len().saturating_sub(1));
    }

    fn next_open(&mut self) {
        let clashes = self.clashes();
        let mut order = (self.at..clashes.len()).chain(0..self.at);
        let next = order.find(|at| clashes.get(*at).is_some_and(|spot| spot.piece.is_open()));
        self.at = next.unwrap_or(self.at);
    }

    /// The ask that settles the clash on screen; `text` is what is taken for [`Side::Own`].
    fn pick(&self, side: Side, text: Option<String>) -> Option<SettleAsk> {
        let (id, saw) = match self.result.whole {
            Some(_) if matches!(side, Side::Both | Side::Own) => return None,
            Some(_) => (WHOLE.to_owned(), self.result.hash.clone()),
            None => {
                let piece = self.shown()?.piece;
                let id = id_of(&self.result.pieces, piece)?;
                (id, hash(piece.now.as_bytes()))
            }
        };
        let saw = Some(saw);
        Some(SettleAsk::Pick {
            id,
            side,
            text,
            saw,
        })
    }

    /// `1 of 2 settled`.
    #[must_use]
    pub fn standing(&self) -> String {
        let (left, total) = (self.left(), self.total());
        match left {
            0 => "all settled".to_owned(),
            left => format!("{} of {total} settled", total.saturating_sub(left)),
        }
    }

    /// What is said once over the clashes: that the beginning is not known, that the file moved.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.result.unknown {
            let why = "The text both began from is not known, so every difference is asked.";
            notes.push(why.to_owned());
        }
        if self.moved {
            let who = self.whose.name();
            notes.push(format!("{who} text changed again. Your answers were kept."));
        }
        notes
    }

    /// The other side's changes nobody was asked about, for a screen that does not list them.
    #[must_use]
    pub fn taken(&self) -> Option<String> {
        let spots = spots(&self.result.pieces);
        let theirs = |spot: &&Spot<'_>| matches!(spot.piece.by, Some(By::Theirs));
        let lines = spots
            .iter()
            .filter(theirs)
            .map(|spot| lines_of(&spot.lines));
        let lines: Vec<String> = lines.collect();
        let shown = lines.iter().take(TAKEN).cloned().collect::<Vec<_>>();
        let name = self.whose.name();
        let (what, did) = match lines.len() {
            0 => return None,
            1 => ("change", "it is"),
            _ => ("changes", "they are"),
        };
        let more = match lines.len().saturating_sub(shown.len()) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let at = shown.join(", ");
        Some(format!(
            "{name} {what} to {at}{more} did not clash, so {did} already in."
        ))
    }

    /// What a list says of a changed piece, and whether it is dealt with.
    #[must_use]
    pub fn row(&self, spot: &Spot<'_>) -> (bool, String) {
        let who = self.whose.who();
        let said = match (&spot.piece.by, &spot.piece.answer) {
            (Some(By::Theirs), _) => format!("only {who} changed it, already in"),
            (Some(By::Yours), _) => "only you changed it".to_owned(),
            (Some(By::Both), _) => "both made the same change".to_owned(),
            (_, None) => return (false, "pick one".to_owned()),
            (_, Some(Side::Yours)) => "yours kept".to_owned(),
            (_, Some(Side::Theirs)) => format!("{who}'s kept"),
            (_, Some(Side::Both)) => "both kept, yours first".to_owned(),
            (_, Some(_)) if spot.piece.now.is_empty() => "neither kept".to_owned(),
            (_, Some(_)) => "your own words".to_owned(),
        };
        (true, said)
    }
}

/// Lines and characters of one text that Ask Yi quotes.
const QUOTED_LINES: usize = 200;
const QUOTED_CHARS: usize = 8_000;

impl Screen {
    /// What Ask Yi puts in the chat: the three texts of the clash on screen. Fences are longer than
    /// any run of backticks inside, so a text never ends its own.
    #[must_use]
    pub fn question(&self) -> Option<String> {
        let spot = self.shown()?;
        let path = &self.result.path;
        let name = self.whose.name();
        let line = spot.lines.start.saturating_add(1);
        // Yi can read the file and the branch; what was typed is in no file, so it asks for that.
        let mine = "ask me for the rest".to_owned();
        let theirs = match &self.whose {
            Whose::Branch(from) => format!("`git show '{from}:{path}'` or {mine}"),
            Whose::Yi | Whose::File => format!("read {path} for the rest"),
        };
        let texts = [
            ("It was", &spot.sides.was, &mine),
            ("Mine", &spot.sides.yours, &mine),
            (&*name, &spot.sides.theirs, &theirs),
        ];
        let runs = texts
            .iter()
            .flat_map(|(_, text, _)| text.split(|c| c != '`'));
        let ticks = runs.map(str::len).max().unwrap_or(0).max(2);
        let fence = "`".repeat(ticks.saturating_add(1));
        let mut out = format!(
            "Two changes to {path} clash. Tell me which to keep, or write one text that does what both mean. Only answer here: do not edit the file, I settle it myself.\n\nLine {line}\n"
        );
        for (name, text, rest) in texts {
            let lines = text.split_inclusive('\n').take(QUOTED_LINES);
            let kept: String = lines.flat_map(str::chars).take(QUOTED_CHARS).collect();
            let end = if kept.is_empty() || kept.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            out.push_str(&format!("{name}:\n{fence}\n{kept}{end}{fence}\n"));
            if kept.len() < text.len() {
                let (some, all) = (kept.lines().count(), text.lines().count());
                let (chars, of) = (kept.chars().count(), text.chars().count());
                out.push_str(&format!(
                    "[… first {some} of {all} lines, {chars} of {of} characters (QUOTED_LINES = {QUOTED_LINES}, QUOTED_CHARS = {QUOTED_CHARS}) · {rest}]\n"
                ));
            }
        }
        Some(out)
    }
}

/// Whose words a line of the result is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Yours,
    Theirs,
    /// Typed over a clash.
    Own,
}

/// A row of the result: what is saved, the lines nobody changed folded away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A line by its 1-based number, and who changed it.
    Line {
        number: usize,
        text: String,
        tint: Option<Tint>,
    },
    /// So many lines nobody changed.
    Fold(usize),
    /// The clash at this place among the clashes is open: nothing stands here yet.
    Open { number: usize, at: usize },
}

/// Unchanged lines the result shows on each side of a change.
const AROUND: usize = 4;

impl Screen {
    #[must_use]
    pub fn rows(&self) -> Vec<Row> {
        let text = crate::settle::text_of(&self.result.pieces);
        let lines: Vec<&str> = text.lines().collect();
        let spots = spots(&self.result.pieces);
        let mut near = vec![false; lines.len()];
        for spot in &spots {
            let from = spot.lines.start.saturating_sub(AROUND);
            let to = spot.lines.end.saturating_add(AROUND).min(near.len());
            near.get_mut(from..to).unwrap_or_default().fill(true);
        }
        let mut rows = Vec::new();
        let mut folded = 0_usize;
        let mut at = 0_usize;
        let mut plain = |rows: &mut Vec<Row>, at: usize, tint: Option<Tint>| {
            let shown = near.get(at) == Some(&true);
            let ends = at.saturating_add(1) >= lines.len()
                || near.get(at.saturating_add(1)) == Some(&true);
            if !shown {
                folded = folded.saturating_add(1);
                // One line folded away would take the row it saves.
                if !ends || folded > 1 {
                    if ends {
                        rows.push(Row::Fold(std::mem::take(&mut folded)));
                    }
                    return;
                }
                folded = 0;
            }
            let text = lines
                .get(at)
                .map_or_else(String::new, |line| (*line).to_owned());
            rows.push(Row::Line {
                number: at.saturating_add(1),
                text,
                tint,
            });
        };
        let mut clash = 0_usize;
        for spot in &spots {
            for line in at..spot.lines.start {
                plain(&mut rows, line, None);
            }
            at = spot.lines.end.max(at);
            if spot.piece.is_open() {
                rows.push(Row::Open {
                    number: spot.lines.start.saturating_add(1),
                    at: clash,
                });
            } else {
                let mine = spot.sides.yours.lines().count();
                for (n, line) in spot.lines.clone().enumerate() {
                    let tint = match (&spot.piece.by, &spot.piece.answer) {
                        (Some(By::Theirs), None) | (_, Some(Side::Theirs)) => Tint::Theirs,
                        (_, Some(Side::Both)) if n >= mine => Tint::Theirs,
                        (_, Some(Side::Own)) => Tint::Own,
                        _ => Tint::Yours,
                    };
                    plain(&mut rows, line, Some(tint));
                }
            }
            clash = clash.saturating_add(usize::from(spot.piece.is_clash()));
        }
        for line in at..lines.len() {
            plain(&mut rows, line, None);
        }
        rows
    }
}

/// Places the "already in" line names; the list and the result show every one.
const TAKEN: usize = 4;

/// `line 6`, `lines 6–8`, or the line a removal stood before.
#[must_use]
pub fn lines_of(lines: &std::ops::Range<usize>) -> String {
    let first = lines.start.saturating_add(1);
    if lines.len() > 1 {
        format!("lines {first}–{}", lines.end)
    } else {
        format!("line {first}")
    }
}

/// How many files the merge of `from` clashes in, and how many of them are left.
#[must_use]
pub fn clashing(from: &str, files: &[BringFile]) -> String {
    let (all, open) = (
        files.len(),
        files.iter().filter(|file| file.left > 0).count(),
    );
    let noun = crate::text::plural(all, "file");
    let left = (open < all).then(|| format!(", {open} to settle"));
    format!("{from} clashes in {all} {noun}{}", left.unwrap_or_default())
}

/// How long ago `at` was, both in unix milliseconds.
#[must_use]
pub fn ago(at: u64, now: u64) -> String {
    match now.saturating_sub(at) / 1000 {
        0..60 => "just now".to_owned(),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s @ 3600..86_400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86_400),
    }
}

/// What a side of a file settled whole says for itself.
#[must_use]
pub fn held_text(held: &Held) -> String {
    match (&held.text, held.bytes) {
        (Some(text), _) => text.clone(),
        (None, Some(bytes)) => format!("{bytes} bytes that are not text"),
        (None, None) => "the file is deleted here".to_owned(),
    }
}

/// `text` without the margin all its lines share, as a side shows in its box.
#[must_use]
pub fn flush(text: &str) -> String {
    let margin = |line: &str| line.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    let least = lines.map(margin).min().unwrap_or_default();
    let cut = text
        .lines()
        .map(|line| line.chars().skip(least).collect::<String>());
    cut.collect::<Vec<_>>().join("\n")
}

/// Invariant: one ask is out at a time and none goes before the host holds the text on screen, so
/// a second quick press never answers a clash by a list that is no longer the one shown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clashes {
    pub screen: Option<Screen>,
    ask: Option<SettleAsk>,
    out: bool,
    saving: bool,
}

impl Clashes {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ask: Some(SettleAsk::Start { again: false }),
            ..Self::default()
        }
    }

    /// Asks again how the clashes stand, unless a more pressing ask waits.
    pub fn look(&mut self) {
        self.ask.get_or_insert(SettleAsk::Start { again: false });
    }

    /// The ask that was out may never be answered.
    pub fn lost(&mut self) {
        self.out = false;
        self.look();
    }

    pub fn start_over(&mut self) {
        self.screen
            .iter_mut()
            .for_each(|screen| screen.moved = false);
        self.ask = Some(SettleAsk::Start { again: true });
    }

    /// Settles the clash on screen; false when that cannot be now. The person's own words settle it
    /// once some are typed.
    pub fn pick(&mut self, side: Side) -> bool {
        self.settle(side, None)
    }

    /// Settles the clash on screen with no text at all.
    pub fn neither(&mut self) -> bool {
        self.settle(Side::Own, Some(String::new()))
    }

    fn settle(&mut self, side: Side, text: Option<String>) -> bool {
        let waits = self.out || !matches!(self.ask, None | Some(SettleAsk::Start { again: false }));
        let Some(screen) = self.screen.as_mut().filter(|_| !waits) else {
            return false;
        };
        let Some(ask) = screen.pick(side, text) else {
            return false;
        };
        screen.moved = false;
        self.ask = Some(ask);
        true
    }

    /// A save is asked for; it goes once the host holds every answer.
    pub fn save(&mut self) {
        self.saving = true;
    }

    /// Whether the save asked for may be made now, once.
    pub fn saves(&mut self) -> bool {
        let now = self.saving && !self.out && self.ask.is_none();
        self.saving &= !now;
        now
    }

    /// The next ask, once the host `holds` the text on screen.
    pub fn next(&mut self, holds: bool) -> Option<SettleAsk> {
        let out = self.out;
        let ask = self.ask.take_if(|_| holds && !out)?;
        self.out = true;
        Some(ask)
    }

    /// Reads the host's answer, and what is said of it; an error closes the screen.
    pub fn answered(
        &mut self,
        answer: Result<SettleResult, String>,
        whose: Whose,
    ) -> Result<Option<&'static str>, String> {
        self.out = false;
        let result = answer?;
        let taken = result.whole.as_ref().and_then(|whole| whole.answer.clone());
        if result.pieces.is_empty() && result.whole.is_none() {
            return Err("Nothing clashes now.".to_owned());
        }
        match taken.filter(|_| result.merging.is_none()) {
            Some(Side::Yours) => {
                return Err("Yours is kept. Save to write the file again.".to_owned());
            }
            Some(_) => return Err("The file stays as it is on disk.".to_owned()),
            None => {}
        }
        let stale = result.stale;
        match &mut self.screen {
            Some(screen) => screen.take(result),
            None => self.screen = Some(Screen::new(result, whose)),
        }
        Ok(stale.then_some("That clash has changed since. Look again, then pick."))
    }
}
