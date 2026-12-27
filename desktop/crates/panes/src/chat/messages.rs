//! Streaming answers and the user's messages.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use crate::chat::composer::again;
use crate::chat::pane::acts::{self, Foot};
use crate::chat::pane::child::spawned;
use crate::chat::pane::{View, chat_mut, toggle};
use crate::chat::tools::Why;
use crate::chat::{notices, pace, plan, recap, tools, waits, work};
use rune::{Cursor, Cycle, El, GrowthSpec, Tx, col, el, memo, row, text};
use rune_kit::Markdown;
use yd_core::address::uri::{Address, hidden};
use yd_core::ids::{EntryId, Millis, PaneId};
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_core::reduce::said::{Level, Notice};
use yd_core::reduce::threads::Thread;
use yd_core::reduce::turns::{CallId, Message, ToolState, Transcript, Turn};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::grid_view::view::show_pane;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::prose::prose as prose_style;
use yd_ui::theme::scale::{RADIUS_CARET, line_hit};
use yd_ui::win::Win;

/// Characters one message may draw; the rest is named in a notice where it is cut.
pub const MAX_CHARS: usize = 20_000;
/// Messages of the open turn drawn; older ones are named in a notice.
pub const MAX_SHOWN: usize = 200;
/// The byte budget a pane starts with: past it the pane draws the tail of the thread and says so.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// The bytes of drawn words one pane keeps. A newtype so a scene or a test can hold a pane to a
/// budget of its own, and so the number is read from where it was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget(pub usize);

impl Default for Budget {
    fn default() -> Self {
        Self(MAX_BYTES)
    }
}
/// Points between the conversation's rows.
pub const GAP: f32 = 8.0;
/// The space over and under the words in a person's bubble.
const BUBBLE: f32 = 6.0;
/// Rows folding open and shut in a turn that is over: a quarter of a second, with no bounce.
pub(super) const FOLD: rune::Spring = rune::Spring::new(0.25, 0.0);
/// Seconds a word of a streaming answer takes to fade in: the framework's feathered edge.
const WORD_FADE: f32 = 0.18;

use yd_core::reduce::said::{ANSWER_TOOL, Answer};
pub use yd_core::reduce::said::{Block, Said};

/// A reply's words, its text blocks joined and trimmed.
fn prose(said: &Said) -> String {
    let text = said.blocks.iter().filter_map(|block| match block {
        Block::Text(text) => Some(text.as_str()),
        Block::Thinking(_) | Block::Call(_) => None,
    });
    text.collect::<String>().trim().to_owned()
}

/// `text` with control and direction marks taken out, cut at `cap` characters; the second
/// value is how many characters there were.
pub fn clean(text: &str, cap: usize) -> (String, usize) {
    let kept = text
        .chars()
        .filter(|&c| (!c.is_control() || c == '\n') && !hidden(c));
    let mut out = String::new();
    let mut total = 0usize;
    for c in kept {
        if total < cap {
            out.push(c);
        }
        total = total.saturating_add(1);
    }
    (out, total)
}

/// `text` for CommonMark: a lone "6." is words, not an empty item, and an only-bold line is a small
/// heading, which the last line of a `live` answer becomes once it is over.
pub fn marked(text: &str, live: bool) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let blank = |at: Option<&&str>| at.is_none_or(|line| line.trim().is_empty());
    let mut out = Vec::with_capacity(lines.len());
    let mut fence: Option<&str> = None;
    for (at, line) in lines.iter().enumerate() {
        let word = line.trim();
        let ticks = ["```", "~~~"].into_iter().find(|f| word.starts_with(f));
        if fence.is_some() || ticks.is_some() {
            fence = match fence {
                Some(open) if ticks == Some(open) => None,
                open => open.or(ticks),
            };
            out.push((*line).to_owned());
            continue;
        }
        let number = word
            .strip_suffix(['.', ')'])
            .filter(|n| (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
        let opens = blank(at.checked_sub(1).and_then(|i| lines.get(i)));
        let next = lines.get(at + 1);
        // A row of dashes or equals signs makes the line over it a heading of its own.
        let ruled = next.is_some_and(|n| {
            let n = n.trim();
            !n.is_empty() && (n.bytes().all(|b| b == b'-') || n.bytes().all(|b| b == b'='))
        });
        let title = line
            .trim_end()
            .strip_prefix("**")
            .and_then(|t| t.strip_suffix("**"))
            .filter(|t| !t.trim().is_empty() && !t.contains("**"))
            .filter(|_| opens && !ruled && (next.is_some() || !live));
        match (number, word.chars().last(), title) {
            (Some(number), Some(stop), _) if opens && blank(next) => {
                out.push(format!("{number}\\{stop}"));
            }
            (_, _, Some(title)) => out.push(format!("#### {title}")),
            _ => out.push((*line).to_owned()),
        }
    }
    out.join("\n")
}

/// One line of text, cleaned and cut at `cap` characters with an ellipsis.
pub fn line(text: &str, cap: usize) -> String {
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let (out, _) = clean(first, usize::MAX);
    yd_core::reduce::state::cut(&out, cap)
}

/// `HH:MM:SS` of a time, in UTC.
pub fn clock(at: Millis) -> String {
    let secs = at.0 / 1000;
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    format!("{h:02}:{m:02}:{s:02}")
}

/// [`clock`] on the device's own clock when `local`, its time zone and daylight saving then.
pub fn wall(at: Millis, local: bool) -> String {
    let Some(ms) = i64::try_from(at.0).ok().filter(|_| local) else {
        return clock(at);
    };
    let at = rune::LocalTime::at(ms);
    format!("{:02}:{:02}:{:02}", at.hour, at.minute, at.second)
}

/// A span of work: `3.4 s` under a minute, `2m 5s` past it.
pub fn span(ms: u64) -> String {
    if ms < 60_000 {
        format!("{}.{} s", ms / 1000, (ms % 1000) / 100)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

/// A token count as the pane header says it: `612`, `41.2K`, `1.3M`.
pub fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}.{}K", n / 1000, (n % 1000) / 100),
        _ => format!("{}.{}M", n / 1_000_000, (n % 1_000_000) / 100_000),
    }
}

/// A model's name without a trailing build or date number: "DeepSeek V4.1 Flash 1017" is
/// "DeepSeek V4.1 Flash".
pub(crate) fn short(name: &str) -> &str {
    match name.rsplit_once(' ') {
        Some((kept, last)) if last.len() >= 4 && last.bytes().all(|b| b.is_ascii_digit()) => kept,
        _ => name,
    }
}

/// The words a person typed in a stored message whose parts are joined a line apart: what comes
/// before the first attached address, on the same line or the next.
pub(crate) fn typed(whole: &str) -> &str {
    let cut = [" yi://", "\nyi://"]
        .iter()
        .filter_map(|at| whole.find(at))
        .min();
    cut.and_then(|cut| whole.get(..cut)).unwrap_or(whole).trim()
}

/// The name the server gives a model id among the thread's options, else the id.
pub fn model_name(thread: &Thread, id: &str) -> String {
    let option = thread.option("model");
    let choices = option.map(|o| o.options.as_slice()).unwrap_or_default();
    let short = id.rsplit('/').next().unwrap_or(id);
    let named = choices
        .iter()
        .find(|c| c.value == id || c.value.rsplit('/').next() == Some(short));
    named.map_or_else(|| short.to_owned(), |c| c.name.clone())
}

/// What the pane draws of a thread: every turn whole, each earlier one under its line.
pub struct Frame<'a> {
    pub key: &'a str,
    pub pane: PaneId,
    /// Earlier turns the reader folded, by number.
    pub folded: &'a [u32],
    /// The folder the thread works in, where its commands ran.
    pub folder: &'a str,
    /// Steps the reader pressed: each is drawn the other way from what [`Frame::view`] opens.
    pub steps: &'a [yd_core::reduce::turns::CallId],
    pub view: crate::chat::pane::View,
    /// Finished plan steps the reader opened, by their row's key.
    pub plans: &'a [String],
    /// Prompts on their way to the idle thread, drawn as the person's words until its turn starts.
    pub sending: &'a [&'a str],
    pub tokens: &'a Tokens,
    pub thread: &'a Thread,
    /// What is drawn: the thread's own turns, or one child agent's.
    pub transcript: &'a Transcript,
    pub now: Millis,
    /// An ask holds this thread up.
    pub held: bool,
    pub moving: bool,
    /// The agent is at work, so the open turn's last run is still going.
    pub running: bool,
    /// The orb is up to say that the agent thinks.
    pub orb: bool,
    /// The reader lifted this pane's byte budget: every turn of the thread is drawn here.
    pub every: bool,
    /// The bytes of drawn words this pane keeps before it draws the tail and says so.
    pub budget: Budget,
    /// Times read on the device's clock, not UTC.
    pub local: bool,
    /// The theme's stamp, which a kept answer is drawn again under.
    pub stamp: u64,
    /// The names of the models met in this frame, each looked up once.
    pub names: RefCell<Vec<(String, String)>>,
    /// The window's one chat page, drawn in the focused chat only.
    pub page: Option<&'a yd_ui::screen::surface::Screen>,
    /// The newest html or svg fence: its message, kind and body.
    pub live: Option<(usize, &'static str, String)>,
    /// The field an asking child's row answers from.
    pub asked: crate::chat::pane::agents::Asked<'a>,
    /// Every plan call of the transcript, read once a frame however many turns hold one.
    pub plan_calls: crate::chat::plan::Plans,
    /// A finger's window with changes to show: the count of files a turn changed opens them.
    pub changes: bool,
    /// Where the pane's reader is, which each turn and its rows report to.
    pub anchor: Option<&'a crate::chat::pane::Anchor>,
    /// A finger's theme: every turn open with no line over it, and a message's line under it
    /// only once the message is tapped.
    pub touch: bool,
    /// The message whose line a tap showed, by its index.
    pub revealed: Option<usize>,
    /// The key of the message just copied, whose button says so.
    pub copied: Option<&'a str>,
    /// Whether the thread takes no edit of a sent message now; none in a child agent's own
    /// conversation, whose prompts are not the person's.
    pub busy: Option<bool>,
}

impl Frame<'_> {
    /// Whether the thought or step `id` is drawn open: as the view opens it, unless pressed.
    pub fn open(&self, id: &CallId, thought: bool) -> bool {
        self.view.opens(thought) != self.steps.contains(id)
    }

    /// Whether a step and the thought that led to it are one row: in the collapsed view, and
    /// under a finger wherever both fold.
    pub fn lean(&self) -> bool {
        self.view == View::Collapsed || (self.touch && self.view == View::Compact)
    }

    /// The turns this pane draws, newest kept: the byte budget cuts whole turns off the front
    /// and a row at the cut names what it let go.
    pub fn conversation(&self) -> Vec<El> {
        let turns = self.transcript.turns();
        let cut = self.transcript.kept(&turns, self.budget.0);
        let mut out = Vec::new();
        if cut > 0 {
            let from = turns.get(cut).map_or(0, |turn| turn.first);
            out.push(self.boundary(from, self.transcript.messages.len()));
        }
        let kept = match self.every {
            true => 0,
            false => cut,
        };
        let last = turns.len().saturating_sub(1);
        for (at, turn) in turns.iter().enumerate().skip(kept) {
            match at == last {
                true => out.push(self.open_turn(Some(*turn))),
                false => out.push(self.earlier(turn)),
            }
        }
        for (n, words) in self.sending.iter().enumerate() {
            let key = format!("{}.sending.{n}", self.key);
            out.push(self.bubble(&key, words));
            out.push(
                row()
                    .w_full()
                    .justify_end()
                    .child(self.by_you("you · sending".to_owned())),
            );
        }
        if turns.is_empty() {
            out.push(self.open_turn(None));
        }
        out
    }

    /// The byte budget's row: what this pane drew of the thread, and the one press that draws the
    /// rest, or puts the budget back once the reader has it all.
    fn boundary(&self, from: usize, total: usize) -> El {
        let mib = MAX_BYTES / (1024 * 1024);
        let words = match self.every {
            true => format!(
                "[…] every message drawn (MAX_BYTES, {mib} MiB lifted here); press to draw the newest only"
            ),
            false => format!(
                "[…] {} of {total} messages drawn (MAX_BYTES, {mib} MiB); press to draw them all",
                total.saturating_sub(from)
            ),
        };
        let pane = self.pane;
        let said = words.clone();
        text(words)
            .key(format!("{}.budget", self.key))
            .font(META)
            .color(colour(self.tokens.faint))
            .wrap()
            .cursor(Cursor::Pointer)
            .label(said)
            .on_press(move |win: &mut Win| {
                chat_mut(win, pane, |chat| chat.every = !chat.every);
            })
    }

    /// The turn being written, drawn as one growth stack so a streamed answer glides. Kept until
    /// the freshness or the reader's own state moves, so a keystroke draws no message again.
    fn open_turn(&self, turn: Option<Turn>) -> El {
        let all = &self.transcript.messages;
        let first = turn.map_or(0, |turn| turn.first);
        let shown = all.get(first..).unwrap_or_default();
        let skip = self.skipped(shown);
        let build = || {
            let mut rows = Vec::new();
            if skip > 0 {
                rows.push(self.notice(&format!(
                    "[…] {} of {} messages of this turn shown (newest, MAX_SHOWN {MAX_SHOWN}); scroll the thread's history for the rest",
                    shown.len().saturating_sub(skip),
                    shown.len()
                )));
            }
            self.range(turn, first..all.len(), skip, &mut rows);
            rows.extend(spawned(self, None));
            self.noted(turn.map_or(Millis(0), |turn| turn.started), &mut rows);
            // Nothing streams into a turn that is over: paced as streamed text is, two hundred
            // steps folded away over three seconds, the pane empty under them.
            let rows = match self.running {
                true => rows,
                false => rows.into_iter().map(|row| row.fold_glide(FOLD)).collect(),
            };
            // Incident: wrapped in a column of their own, the rows were no growth rows, and a
            // streamed answer drew its whole height on its first frame.
            self.turn("open", rows).growth(GrowthSpec::default())
        };
        match self.edition(shown) {
            Some(version) => memo(format!("{}.messages", self.key), version, build),
            None => build(),
        }
    }

    /// How many of the open turn's messages are left out: all but the newest [`MAX_SHOWN`]. A
    /// folded run is counted from its first step, or its count would move with every message.
    fn skipped(&self, shown: &[Message]) -> usize {
        let skip = shown.len().saturating_sub(MAX_SHOWN);
        if self.view != View::Collapsed || skip == 0 {
            return skip;
        }
        let speaks = |message: &Message| {
            message.said().is_some_and(|said| {
                said.user || said.blocks.iter().any(|b| matches!(b, Block::Text(_)))
            })
        };
        let before = shown.get(..skip).unwrap_or_default();
        let spoke = before.iter().rposition(speaks);
        spoke.map_or(0, |at| at.saturating_add(1))
    }

    /// What the kept rows were built from, hashed; none while a row holds a field or a clock.
    /// Incident: the open turn's messages were read again on every keystroke.
    fn edition(&self, shown: &[Message]) -> Option<u64> {
        let agents = &self.thread.agents;
        let asking = agents
            .iter()
            .any(|agent| agent.ended().is_none() && agent.question().is_some());
        if asking || self.asked.edit.is_some() || self.page.is_some() {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        plan::stamp(self, shown.iter().flat_map(Message::calls))?.hash(&mut hasher);
        self.transcript.fresh.hash(&mut hasher);
        (self.moving, self.held, self.folder, self.stamp, self.view).hash(&mut hasher);
        (self.running, self.orb, self.copied, self.busy).hash(&mut hasher);
        self.steps.hash(&mut hasher);
        self.plans.hash(&mut hasher);
        pace::hash(&mut hasher);
        let ending = self.asked.ending.map(|child| child.agent.as_str());
        ending.hash(&mut hasher);
        let live = self
            .live
            .as_ref()
            .map(|(at, mime, body)| (*at, *mime, body));
        live.hash(&mut hasher);
        self.thread.recap.hash(&mut hasher);
        for note in &self.thread.notes {
            (note.at.0, &note.text, note.asked).hash(&mut hasher);
        }
        let choices = self
            .thread
            .option("model")
            .map(|option| option.options.as_slice());
        for choice in choices.unwrap_or_default() {
            (&choice.value, &choice.name).hash(&mut hasher);
        }
        let writing = self
            .transcript
            .messages
            .last()
            .is_some_and(|m| m.done.is_none());
        let running = agents.iter().any(|agent| agent.ended().is_none());
        (writing || running).then_some(self.now.0).hash(&mut hasher);
        for agent in agents {
            let facts = (
                agent.id.as_str(),
                agent.ended(),
                agent.last_seen.0,
                agent.gone,
                agent.flagged.map(|at| at.0),
                &agent.update.name,
            );
            facts.hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    /// Incident: drawn open, two thousand earlier turns were built again on every keystroke,
    /// 129 ms a frame. A turn nothing in can change any more is kept until what it shows does.
    fn earlier(&self, turn: &Turn) -> El {
        let part = turn.number.to_string();
        let build = || {
            let mut rows: Vec<El> = (!self.touch)
                .then(|| self.folded(turn))
                .into_iter()
                .collect();
            if self.touch || !self.folded.contains(&turn.number) {
                let end = turn.first.saturating_add(turn.len);
                self.range(Some(*turn), turn.first..end, 0, &mut rows);
            }
            self.turn(&part, rows)
        };
        match self.settled(turn) {
            Some(version) => memo(format!("{}.turns.{part}", self.key), version, build),
            None => build(),
        }
    }

    /// What an earlier turn shows that can still move, hashed; none while a call or a child
    /// of it runs or it holds the live page, which follow the clock or the page instead.
    fn settled(&self, turn: &Turn) -> Option<u64> {
        let end = turn.first.saturating_add(turn.len);
        let messages = self.transcript.messages.get(turn.first..end)?;
        let mut live = self.live.iter();
        if live.any(|(at, ..)| (turn.first..end).contains(at)) || pace::waits(&(turn.first..end)) {
            return None;
        }
        let mut hasher = std::hash::DefaultHasher::new();
        // A table in this turn is changed by calls of any later one.
        if let Some(tables) = plan::stamp(self, messages.iter().flat_map(Message::calls))? {
            (tables, self.transcript.fresh).hash(&mut hasher);
        }
        let what = (
            turn.number,
            turn.first,
            turn.len,
            turn.started.0,
            turn.steps,
        );
        what.hash(&mut hasher);
        let reader = (
            (
                self.folded.contains(&turn.number),
                self.touch,
                self.revealed,
                (self.copied, self.busy),
            ),
            self.plans,
            self.stamp,
            self.view,
        );
        (reader, self.moving, self.folder, self.held).hash(&mut hasher);
        // A thought's open state is keyed by its message's index, `thought.<message>`, and so are
        // a note's and a run's of words to the model.
        let opened = self.steps.iter().map(CallId::as_str).filter(|step| {
            let at = step.split('.').nth(1);
            at.and_then(|at| at.parse::<usize>().ok())
                .is_some_and(|at| (turn.first..end).contains(&at))
        });
        opened.for_each(|step| step.hash(&mut hasher));
        for id in messages.iter().flat_map(Message::calls) {
            let call = self.transcript.tools.get(id);
            if call.is_some_and(|call| !matches!(call.state, ToolState::Done | ToolState::Failed)) {
                return None;
            }
            self.steps
                .iter()
                .any(|step| step.as_str() == id)
                .hash(&mut hasher);
            let children = self.thread.agents.iter();
            for child in
                children.filter(|a| a.spawned_by.as_ref().is_some_and(|by| by.as_str() == id))
            {
                let ended = child.ended()?;
                (child.id.as_str(), ended, child.last_seen.0, child.gone).hash(&mut hasher);
                child.flagged.map(|at| at.0).hash(&mut hasher);
            }
        }
        Some(hasher.finish())
    }

    /// One turn as one keyed row of the timeline, so the timeline lays out only the turns near
    /// the window; the timeline's gap is kept between the turn's own rows.
    fn turn(&self, part: &str, rows: Vec<El>) -> El {
        let rows = rows.into_iter().map(|row| {
            let key = row.key_ref().map(str::to_owned);
            self.mark(row, key)
        });
        col()
            .key(format!("{}.turns.{part}", self.key))
            .w_full()
            .gap(GAP)
            .children(rows)
    }

    /// `row`, reporting where it sits to the pane's anchor, which scrolls back to it by `key`.
    pub(crate) fn mark(&self, row: El, key: Option<String>) -> El {
        match self.anchor {
            Some(anchor) => anchor.row(row, key),
            None => row,
        }
    }

    /// Incident: each answer read its whole turn again to count changed files, 3,600 reads
    /// a frame for sixty answers. A turn's messages at `range` are read once, from `skip` on.
    fn range(&self, turn: Option<Turn>, range: Range<usize>, skip: usize, out: &mut Vec<El>) {
        let messages = self.transcript.messages.get(range.clone());
        let messages = messages.unwrap_or_default();
        let read: Vec<Option<Said>> = messages.iter().map(|message| message.said()).collect();
        let files = turn.map_or(0, |_| self.changed(&read));
        // Record 3.4.3: tool rows sit one under the next, 20 apart, whichever message of the
        // turn called them; only what is said between them takes the conversation's gap.
        let mut steps = Vec::new();
        let mut plan = plan::Track::new(turn.map_or(0, |turn| turn.number));
        let folds = self.view == View::Collapsed;
        let mut work = work::Run::default();
        let mut told: Vec<(String, Notice)> = Vec::new();
        let close = |told: &mut Vec<(String, Notice)>, at: usize, out: &mut Vec<El>| {
            if !told.is_empty() {
                out.extend(notices::fold(self, at.saturating_sub(told.len()), told));
                told.clear();
            }
        };
        let mut drafted: Option<String> = None;
        let mut answered: Option<usize> = None;
        for (index, (message, said)) in messages.iter().zip(&read).enumerate().skip(skip) {
            let at = range.start.saturating_add(index);
            if let Some((job, printed)) = self.transcript.arrival(message) {
                let key = format!("{}.arrived.{at}", self.key);
                let row = || waits::arrived(self.tokens, &key, &job, &printed);
                if work.going() {
                    work.note(message, (at, 0), vec![row()]);
                    continue;
                }
                plan.said(self, &mut steps);
                flush(&mut steps, out);
                close(&mut told, at, out);
                out.push(row());
                continue;
            }
            if let Some(watch) = message.watched() {
                let key = format!("{}.watched.{at}", self.key);
                let row = || waits::watched(self.tokens, &key, &watch);
                if work.going() {
                    work.note(message, (at, 0), vec![row()]);
                    continue;
                }
                plan.said(self, &mut steps);
                flush(&mut steps, out);
                close(&mut told, at, out);
                out.push(row());
                continue;
            }
            let ended = message.told_end();
            if ended.is_some_and(|id| self.thread.agents.iter().any(|agent| agent.id == id)) {
                continue;
            }
            if let Some(notice) = message.notice() {
                let key = format!("{}.notice.{at}", self.key);
                if work.going() && notice.level == Level::Model {
                    work.note(message, (at, 0), notices::fold(self, at, &[(key, notice)]));
                    continue;
                }
                plan.said(self, &mut steps);
                flush(&mut steps, out);
                work.land(self, false, out);
                if notice.level == Level::Model {
                    told.push((key, notice));
                } else {
                    close(&mut told, at, out);
                    out.push(notices::one(self, &key, &notice));
                }
                continue;
            }
            let Some(said) = said else { continue };
            // Incident: a model that wrote its answer beside the `answer` call showed it twice,
            // there and in the reply the host appends with the same words.
            let calls = said.blocks.iter().filter_map(|block| match block {
                Block::Call(id) => Some(id.as_str()),
                Block::Text(_) | Block::Thinking(_) => None,
            });
            let answers = calls.clone().any(|id| {
                let call = self.transcript.tools.get(id);
                call.is_some_and(|call| call.name == ANSWER_TOOL)
            });
            let plain = !said.user && calls.count() == 0;
            if plain && drafted.take().is_some_and(|draft| draft == prose(said)) {
                continue;
            }
            let from = answered.take().filter(|_| plain);
            let draft = (answers && !said.user).then(|| prose(said));
            drafted = draft.filter(|draft| !draft.is_empty());
            answered = said.answer.as_ref().map(|_| at);
            close(&mut told, at, out);
            let later = read.get(index.saturating_add(1)..).unwrap_or_default();
            let writes = said
                .answer
                .as_ref()
                .filter(|answer| self.stands(answer, said, later));
            let at = Place {
                at,
                turn,
                files,
                writes: writes.is_some(),
                from,
            };
            let work = folds.then_some(&mut work);
            self.message(message, said, at, (&mut steps, &mut plan, work), out);
        }
        plan.end(self, &mut steps, out);
        flush(&mut steps, out);
        let newest = range.end == self.transcript.messages.len();
        work.land(self, self.running && newest, out);
        close(&mut told, range.end, out);
    }

    /// Whether the reply an `answer` call carries is drawn from the call: until the host stores
    /// that reply or refuses it, unless the model wrote the same words beside the call.
    fn stands(&self, answer: &Answer, said: &Said, later: &[Option<Said>]) -> bool {
        let refused = self.transcript.tools.get(answer.call.as_str());
        let refused = refused.is_some_and(|call| {
            call.state == ToolState::Failed
                || call.details.get("outcome").and_then(|o| o.as_str()) == Some("held")
        });
        let stored = later.iter().flatten().any(|said| {
            let calls = said.blocks.iter().any(|b| matches!(b, Block::Call(_)));
            !said.user && !calls && !prose(said).is_empty()
        });
        !refused && !stored && !prose(said).starts_with(answer.words.trim())
    }

    /// What the server said of this thread since `since` that is for the reader: a refused
    /// start, a failure. Its notes, not its messages, so they follow the turn they came in.
    fn noted(&self, since: Millis, out: &mut Vec<El>) {
        if !std::ptr::eq(self.transcript, &self.thread.transcript) {
            return;
        }
        let notes = self.thread.notes.iter().enumerate();
        for (n, note) in notes.filter(|(_, note)| note.at >= since) {
            let notice = Notice::read(None, &note.text);
            if let Some(notice) = notice.filter(|notice| note.asked || notice.level.yours()) {
                out.push(notices::one(
                    self,
                    &format!("{}.note.{n}", self.key),
                    &notice,
                ));
            }
        }
        let recap = self.thread.recapped(since);
        out.extend(recap.map(|recap| recap::view(self.tokens, self.key, recap, BODY)));
    }

    pub(super) fn notice(&self, words: &str) -> El {
        text(words)
            .font(META)
            .color(colour(self.tokens.faint))
            .wrap()
    }

    fn thought(&self, key: &str, id: CallId, words: &str, took: Option<Millis>) -> Vec<El> {
        let open = self.open(&id, true);
        thought(self.tokens, self.pane, (key, id), words, (open, took), BODY)
    }

    /// The line over a turn before the open one: what was asked, its steps and its time. A
    /// press, or Return on it, folds the turn to the line and opens it again.
    fn folded(&self, turn: &Turn) -> El {
        let all = self.transcript.messages.get(turn.first..);
        let range = all.unwrap_or_default().iter().take(turn.len);
        // The turn's prompt opens it; its steps are counted where it is folded from the wire.
        let ended = range.clone().map(|m| m.done.unwrap_or(m.at)).max();
        let ended = ended.unwrap_or(turn.started).max(turn.started);
        let prompt = range
            .clone()
            .next()
            .and_then(|message| message.said())
            .filter(|said| said.user);
        let typed = prompt
            .iter()
            .flat_map(|said| &said.blocks)
            .find_map(|b| match b {
                Block::Text(words) => {
                    Some(line(words.split(" yi://").next().unwrap_or_default(), 120))
                }
                Block::Thinking(_) | Block::Call(_) => None,
            });
        let asked = typed.unwrap_or_default();
        let steps = turn.steps;
        let mut words = format!("Turn {} · {asked}", turn.number);
        match steps {
            0 => {}
            1 => words.push_str(" · 1 step"),
            n => words.push_str(&format!(" · {n} steps")),
        }
        words.push_str(&format!(
            " · {}",
            span(ended.0.saturating_sub(turn.started.0))
        ));
        let open = !self.folded.contains(&turn.number);
        let (pane, number) = (self.pane, turn.number);
        row()
            .key(format!("{}.turn.{}", self.key, turn.number))
            .w_full()
            .h(line_hit(self.tokens).max(18.0))
            .gap(5.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .label(format!("{} {words}", if open { "Close" } else { "Open" }))
            .on_press(move |win: &mut Win| {
                chat_mut(win, pane, |chat| {
                    match chat.folded.iter().position(|n| *n == number) {
                        Some(at) => {
                            chat.folded.remove(at);
                        }
                        None => chat.folded.push(number),
                    }
                });
            })
            .child(
                text(if open { "▾" } else { "▸" })
                    .font(META)
                    .color(colour(self.tokens.faint)),
            )
            .child(
                text(words)
                    .font(BODY)
                    .color(colour(self.tokens.faint))
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
    }

    /// Draws `message`, read as `said`, into `out`; its tool rows wait in `steps` for the
    /// rows that follow.
    fn message<'r>(
        &'r self,
        message: &Message,
        said: &'r Said,
        place: Place,
        (steps, plan, mut work): Waiting<'_, 'r>,
        out: &mut Vec<El>,
    ) {
        let key = format!("{}.message.{}", self.key, place.at);
        if said.user {
            self.speaks((steps, plan, work), false, out);
            out.extend(self.user(&key, message, said, place));
            return;
        }
        if said.stopped {
            self.speaks((steps, plan, work.as_deref_mut()), false, out);
            // A Stop is the person's own act, not a fault: it reads as the turn's meta line.
            out.push(
                text(format!("Stopped · {}", wall(message.at, self.local)))
                    .key(format!("{key}.stopped"))
                    .font(META)
                    .color(colour(self.tokens.faint)),
            );
        }
        let mut led = None;
        // The reply the foot belongs to: under a pointer the two light up together.
        let mut spoken = key.clone();
        for (n, block) in said.blocks.iter().enumerate() {
            let at = (place.at, n);
            match block {
                Block::Text(words) => {
                    self.speaks((steps, plan, work.as_deref_mut()), false, out);
                    // The stored reply takes the place, and the key, of the one its call drew.
                    let (key, tap) = match place.from {
                        Some(from) => self.replied(from),
                        None => (key.clone(), format!("{key}.said.{n}")),
                    };
                    spoken.clone_from(&key);
                    out.push(self.reply((&key, tap), words, message, said, place));
                    if let (Some(screen), Some((at, mime, body))) = (self.page, &self.live)
                        && *at == place.at
                        && message.done.is_some()
                        && words.contains(body.as_str())
                    {
                        let key = format!("{key}.live");
                        let page = crate::live_page::view(
                            &key,
                            None,
                            yd_core::feed::CHAT_PAGE,
                            screen,
                            (mime, body),
                            320.0,
                        );
                        out.push(page);
                    }
                }
                Block::Thinking(words) => {
                    let key = format!("{key}.thought.{n}");
                    let took = message.thought(n);
                    if message.thinks(n, said.blocks.len()) {
                        flush(steps, out);
                        let Some(work) = work.as_deref_mut() else {
                            out.extend(thinking(self.tokens, &key, words, took, THINKING));
                            continue;
                        };
                        let rows = thinking(self.tokens, &key, words, took, TRAILED);
                        // The orb says that Yi thinks; the measure would say it twice.
                        let rows = rows.into_iter().skip(usize::from(self.orb));
                        work.think(message, at, rows.collect());
                        work.land(self, self.running, out);
                        continue;
                    }
                    let next = said.blocks.get(n.saturating_add(1));
                    let leads = self.lean()
                        && matches!(next, Some(Block::Call(id)) if self.transcript.tools.get(id.as_str()).is_some_and(tools::plain));
                    if leads {
                        led = Some(Why { words });
                        continue;
                    }
                    let id = CallId::new(format!("thought.{}.{n}", place.at));
                    let rows = self.thought(&key, id, words, took);
                    match work.as_deref_mut() {
                        Some(work) => work.note(message, at, rows),
                        None => {
                            flush(steps, out);
                            out.extend(rows);
                        }
                    }
                }
                Block::Call(id) => {
                    let led = led.take();
                    let call = self.transcript.tools.get(id.as_str());
                    let answer = said.answer.as_ref().filter(|answer| answer.call == *id);
                    if let Some(answer) = answer.filter(|_| place.writes) {
                        self.speaks((steps, plan, work.as_deref_mut()), false, out);
                        let (key, tap) = self.replied(place.at);
                        spoken.clone_from(&key);
                        out.push(self.reply((&key, tap), &answer.words, message, said, place));
                    }
                    if answer.is_some() || call.is_some_and(|call| call.name == ANSWER_TOOL) {
                        continue;
                    }
                    let children = spawned(self, Some(id.as_str()));
                    // Named by its thought, which the run began with while it was still read.
                    let at = (at.0, at.1.saturating_sub(usize::from(led.is_some())));
                    if let (Some(work), Some(call)) = (work.as_deref_mut(), call) {
                        work.call(message, at, (call, led), children);
                        continue;
                    }
                    if let Some(call) = call {
                        plan.call(self, (call, led), steps, out);
                    }
                    if children.is_some() {
                        plan.hold();
                    }
                    steps.extend(children);
                }
            }
        }
        let wrote = said.blocks.iter().any(|b| matches!(b, Block::Text(_)));
        if !wrote && !place.writes {
            return;
        }
        let shown = !self.touch || self.revealed == Some(place.at);
        let line = shown.then(|| self.meta(&spoken, message, said, place));
        // A reply still being written is not whole yet: its button comes with its end.
        match message.done {
            Some(_) => out.push(self.foot(&spoken, (message, said), (line, 0.0), place)),
            None => out.extend(line),
        }
    }

    /// Something other than a step comes next: what waits is drawn before it.
    fn speaks(&self, (steps, plan, work): Waiting, live: bool, out: &mut Vec<El>) {
        plan.said(self, steps);
        flush(steps, out);
        if let Some(work) = work {
            work.land(self, live, out);
        }
    }

    /// The keys of the reply the `answer` call of message `at` carries, and of its tap.
    fn replied(&self, at: usize) -> (String, String) {
        let key = format!("{}.message.{at}.reply", self.key);
        (key.clone(), format!("{key}.said"))
    }

    /// Words the agent says; on a phone a tap on them shows their line.
    fn reply(
        &self,
        (key, tap): (&str, String),
        words: &str,
        message: &Message,
        said: &Said,
        place: Place,
    ) -> El {
        let answer = self.answer((key, place.at), words, message.done.is_none());
        match self.touch {
            true => {
                let line = self.meta_words(message, said, place);
                self.tapped(tap, answer, place.at, line)
            }
            false => answer,
        }
    }

    fn user(&self, key: &str, message: &Message, said: &Said, place: Place) -> Vec<El> {
        let at = place.at;
        let words: Vec<&str> = said
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text(t) => Some(t.as_str()),
                Block::Thinking(_) | Block::Call(_) => None,
            })
            .collect();
        let whole = words.join("\n");
        // The server stores what was attached as addresses after the words typed.
        let attached = whole
            .split_whitespace()
            .filter_map(|word| word.parse::<Address>().ok())
            .collect::<Vec<_>>();
        let (shown, total) = clean(typed(&whole), MAX_CHARS);
        // A phone's bubble is the person's by its side alone.
        let mut meta = match self.touch {
            true => wall(message.at, self.local),
            false => format!("you · {}", wall(message.at, self.local)),
        };
        if !attached.is_empty() {
            let files = attached
                .iter()
                .all(|a| matches!(a.kind(), Kind::File | Kind::Lines));
            let noun = if files { "files" } else { "things" };
            meta.push_str(&format!(" · {} {noun} in context", attached.len()));
        }
        let bubble = self.bubble(key, &shown);
        let mut out = vec![match self.touch {
            true => self.tapped(format!("{key}.said"), bubble, at, meta.clone()),
            false => bubble,
        }];
        if total > MAX_CHARS {
            out.push(self.cut(total));
        }
        let line = (!self.touch || self.revealed == Some(at)).then(|| self.by_you(meta));
        let pad = if total > MAX_CHARS { 0.0 } else { BUBBLE };
        out.push(self.foot(key, (message, said), (line, pad), place));
        out
    }

    /// The row under a message that ends in `pad` empty points: `line`, what it was and when, and
    /// its buttons.
    fn foot(
        &self,
        key: &str,
        (message, said): (&Message, &Said),
        (line, pad): (Option<El>, f32),
        place: Place,
    ) -> El {
        let entry = message.entry.as_ref().map(EntryId::as_str);
        let of = |copied: &str| {
            let stored = copied.split_once('/');
            copied == key || stored.is_some_and(|(_, at)| Some(at) == entry)
        };
        Foot {
            tokens: self.tokens,
            key,
            copied: self.copied.is_some_and(of),
            user: said.user,
            pad,
            edit: self.busy.filter(|_| message.opens_turn()).map(|busy| {
                let refused = again::refusal(busy, message);
                (self.pane, place.at, refused)
            }),
        }
        .view(line, acts::words(said, place.writes))
    }

    /// The person's words, at the right in their bubble.
    fn bubble(&self, key: &str, words: &str) -> El {
        let whole = row().w_full().justify_end().pl(24.0);
        whole.hover_group_shared(Foot::over(key)).child(
            col()
                .key(format!("{key}.bubble"))
                .shrink()
                .min_w(0.0)
                .px(9.0)
                .py(BUBBLE)
                .radius(10.0)
                .fill(colour(self.tokens.raised))
                .child(
                    text(words.to_owned())
                        .font(BODY)
                        .color(colour(self.tokens.fg))
                        .wrap_anywhere()
                        .selectable(true)
                        .selection_color(a11y::selection(self.tokens)),
                ),
        )
    }

    /// The line under the person's bubble.
    fn by_you(&self, meta: String) -> El {
        text(meta)
            .font(META)
            .color(colour(self.tokens.faint))
            .truncate()
            .min_w(0.0)
    }

    fn cut(&self, total: usize) -> El {
        self.notice(&format!(
            "[…] {MAX_CHARS} of {total} characters drawn (the message cap); copy the message for the rest"
        ))
    }

    /// Incident: finished answers were parsed again every frame, 9 ms a keystroke for sixty.
    /// A whole answer is kept until its words or the theme change.
    fn answer(&self, (key, at): (&str, usize), words: &str, streaming: bool) -> El {
        let (part, waits) = pace::shown(at, words);
        if streaming || waits {
            // Words fade in as they arrive; under reduced motion they are simply there.
            let fades = self.moving || waits;
            return self.written(key, part, Some(if fades { WORD_FADE } else { 0.0 }));
        }
        let kept = (words, self.stamp);
        memo(format!("{key}.answer"), kept, || {
            self.written(key, words, None)
        })
    }

    fn written(&self, key: &str, words: &str, fade: Option<f32>) -> El {
        let streaming = fade.is_some();
        let (shown, total) = clean(words, MAX_CHARS);
        let fences = match streaming {
            true => Vec::new(),
            false => yi_browser::visual_fences(&shown),
        };
        let style = prose_style(self.tokens, BODY.lh(17.25));
        // Markdown sets inline code between direction isolates; the label is the plain words.
        let words = shown.replace('`', "");
        let folder = self.folder.to_owned();
        let body = Markdown::new(marked(&shown, streaming))
            .streaming(streaming)
            .reveal(fade.unwrap_or(0.0))
            .selectable(true)
            .wrap_anywhere(true)
            .images(move |src| crate::chat::pictures::picture(&folder, src))
            .image_frame(crate::chat::pictures::pressable(self.folder.to_owned()))
            .render(&style);
        let mut answer = col()
            .key(format!("{key}.answer"))
            .label(words)
            .w_full()
            .hover_group_shared(Foot::over(key))
            .gap(2.0)
            .streaming(streaming)
            .child(body);
        if total > MAX_CHARS {
            answer = answer.child(self.cut(total));
        }
        for (n, (mime, body)) in fences.into_iter().enumerate() {
            answer = answer.child(self.view_link(key, n, mime, body));
        }
        if streaming {
            answer = answer.child(self.caret());
        }
        answer
    }

    /// Under a finished answer's html or svg fence: a press opens it as a page in the web pane;
    /// a fence past the cap names the cap instead.
    fn view_link(&self, key: &str, n: usize, mime: &'static str, body: String) -> El {
        let chars = body.chars().count();
        if chars > yi_browser::MAX_FENCE {
            return self.notice(&format!(
                "[…] page not drawn: the fence is {chars} characters, past the {} cap (MAX_FENCE); \
                 write it to a file and link it",
                yi_browser::MAX_FENCE
            ));
        }
        let words = if mime == "image/svg+xml" {
            "View the SVG"
        } else {
            "View the page"
        };
        text(words)
            .key(format!("{key}.view.{n}"))
            .font(META)
            .color(colour(self.tokens.accent))
            .cursor(Cursor::Pointer)
            .label(words)
            .on_press(move |win: &mut Win, tx: &mut rune::Tx| Self::open_page(win, tx, mime, &body))
    }

    /// Writes an html or svg fence as a page file and shows it in the window's web pane, which runs
    /// it in the page engine; a fence past the cap opens nothing.
    fn open_page(win: &mut Win, tx: &mut rune::Tx, mime: &str, body: &str) {
        if body.chars().count() > yi_browser::MAX_FENCE {
            return;
        }
        let Ok(file) = yi_browser::page_file(&yi_browser::page_html(mime, body)) else {
            return;
        };
        open_file(win, tx, &file);
    }

    /// The working caret: it blinks while the answer streams, and holds still under reduced
    /// motion.
    fn caret(&self) -> El {
        const BLINK: Cycle = Cycle {
            period: 1.0,
            phase: 0.0,
            stops: &[(0.0, 1.0), (0.5, 1.0), (0.5, 0.0), (1.0, 0.0)],
            still: 1.0,
            fps: 4.0,
        };
        let caret = el()
            .size(6.0, 12.0)
            .radius(RADIUS_CARET.of(self.tokens))
            .fill(colour(self.tokens.accent));
        if self.moving {
            caret.cycle(BLINK)
        } else {
            caret
        }
    }

    /// `shown`, which a tap shows the line of message `at` under and a second tap hides; a
    /// screen reader hears the line as its description all along.
    fn tapped(&self, key: String, shown: El, at: usize, line: String) -> El {
        let pane = self.pane;
        col()
            .key(key)
            .w_full()
            .min_h(line_hit(self.tokens))
            .justify_center()
            .description(line)
            .child(shown)
            .on_press(move |win: &mut Win| {
                chat_mut(win, pane, |chat| {
                    chat.revealed = (chat.revealed != Some(at)).then_some(at);
                });
            })
    }

    fn meta(&self, key: &str, message: &Message, said: &Said, place: Place) -> El {
        let words = self.meta_words(message, said, place);
        self.meta_line(key, message, place, words)
    }

    /// The line under a reply: its model, when it ended, how long it took, what it spent.
    fn meta_words(&self, message: &Message, said: &Said, place: Place) -> String {
        match message.done {
            None => {
                let secs = self.now.0.saturating_sub(message.at.0) / 1000;
                let mut words = String::from("writing");
                if let Some(rate) = said.output.checked_div(secs) {
                    words.push_str(&format!(" · {rate} tokens a second"));
                }
                if self.held {
                    words.push_str(" · held for your approval");
                }
                words
            }
            Some(done) => {
                let started = place.turn.map_or(message.at, |turn| turn.started);
                // A provider that reports no usage gives zero, which is not what was spent.
                let spent = match said.output {
                    0 => "no usage reported".to_owned(),
                    n => format!("{n} tokens"),
                };
                let mut words = format!(
                    "{} · {} · {} · {spent}",
                    short(&self.named(&said.model)),
                    wall(done, self.local),
                    span(done.0.saturating_sub(started.0)),
                );
                match place.files {
                    0 => {}
                    1 => words.push_str(" · 1 file changed"),
                    n => words.push_str(&format!(" · {n} files changed")),
                }
                words
            }
        }
    }

    fn meta_line(&self, key: &str, message: &Message, place: Place, words: String) -> El {
        let tint = colour(self.tokens.faint);
        let line = text(words)
            .key(format!("{key}.meta"))
            .font(META.lh(13.0))
            .color(tint)
            .truncate()
            .min_w(0.0);
        if !self.changes || place.files == 0 || message.done.is_none() {
            return line;
        }
        // Changes has no button in a narrow window's bar: this line is the way to it.
        row()
            .key(format!("{key}.changed"))
            .role("button")
            .label("Show the changes")
            .shrink()
            .min_w(0.0)
            .h(line_hit(self.tokens))
            .center_y()
            .cursor(Cursor::Pointer)
            .child(line)
            .on_press(|win: &mut Win, tx: &mut Tx| {
                show_pane(win, tx, PaneKind::Changes);
            })
    }

    /// [`model_name`] of `id`. Incident: every answer looked its model up among the thread's
    /// choices, a hundred of them split at each slash, which took a fifth of a long frame.
    fn named(&self, id: &str) -> String {
        let known = self.names.try_borrow().ok().and_then(|names| {
            let found = names.iter().find(|(model, _)| model == id);
            found.map(|(_, name)| name.clone())
        });
        known.unwrap_or_else(|| {
            let name = model_name(self.thread, id);
            if let Ok(mut names) = self.names.try_borrow_mut() {
                names.push((id.to_owned(), name.clone()));
            }
            name
        })
    }

    /// Files a turn's steps changed, from its messages as read: each path an edit names, once.
    fn changed(&self, read: &[Option<Said>]) -> usize {
        let calls = read.iter().flatten().flat_map(|said| &said.blocks);
        let mut paths: Vec<String> = calls
            .filter_map(|block| match block {
                Block::Call(id) => self.transcript.tools.get(id.as_str()),
                Block::Text(_) | Block::Thinking(_) => None,
            })
            .filter(|call| call.details.get("added").is_some())
            .filter_map(tools::target)
            .collect();
        paths.sort();
        paths.dedup();
        paths.len()
    }
}

pub(super) fn open_file(win: &mut Win, tx: &mut rune::Tx, path: &std::path::Path) {
    use yd_core::command::table::{Run, Target};
    use yd_core::command::tools::web;
    let kind = yd_core::pane::PaneKind::Web;
    let Some(pane) = yd_ui::grid_view::view::show_pane(win, tx, kind) else {
        return;
    };
    let mut asked = Run::new(web::OPEN).on(Target::Pane(pane));
    asked.text = Some(format!("file://{}", path.display()));
    yd_ui::menu::command_box::run(win, tx, asked);
}

/// The rows not yet drawn: the steps, the plan step they sit under, and the run that folds them
/// all in the collapsed view.
type Waiting<'a, 'r> = (
    &'a mut Vec<El>,
    &'a mut plan::Track,
    Option<&'a mut work::Run<'r>>,
);

/// Where a message sits: its number in the transcript, its turn, and the files that turn's
/// steps changed.
#[derive(Clone, Copy)]
struct Place {
    at: usize,
    turn: Option<Turn>,
    files: usize,
    /// The message's `answer` call draws the reply it carries.
    writes: bool,
    /// The message whose `answer` call carried this reply first.
    from: Option<usize>,
}

/// Lines of a thought drawn while it is reasoned, its newest: the terminal's window of one.
pub(crate) const THINKING: f32 = 8.0;
/// The same under a run's trail, whose lines stand over it.
const TRAILED: f32 = 4.0;
/// Bytes of it laid out for them: more than fill the window at a document's width.
const THINKING_BYTES: usize = 2_400;

/// The tail of `words` that a live thought's window draws. Its start moves a line, or half the
/// window, at a time: one that moved a word at a time would wrap every line anew each frame.
fn newest(words: &str) -> &str {
    let over = words.len().saturating_sub(THINKING_BYTES);
    if over == 0 {
        return words;
    }
    let step = THINKING_BYTES / 2;
    let mut from = over.div_ceil(step).saturating_mul(step).min(words.len());
    from = from.saturating_sub(step / 2);
    while !words.is_char_boundary(from) {
        from = from.saturating_add(1);
    }
    let tail = words.get(from..).unwrap_or_default();
    let line = tail.split_once('\n').map(|(_, rest)| rest);
    line.filter(|rest| rest.len() > step / 2).unwrap_or(tail)
}

/// Whole seconds, as a line that counts them says it: `34 s`, `2m 5s`.
pub fn took(ms: u64) -> String {
    match ms {
        0..60_000 => format!("{} s", ms / 1_000),
        _ => span(ms),
    }
}

/// `Thinking · 12 s · 3.1K chars`, or `Thought` once it is over: counted, never summarised.
fn measured(word: &str, words: &str, at: Option<Millis>) -> String {
    let chars = u64::try_from(words.chars().count()).unwrap_or(u64::MAX);
    let ran = at.filter(|ran| ran.0 >= 1_000);
    let ran = ran.map(|ran| format!(" · {}", took(ran.0)));
    format!("{word}{} · {} chars", ran.unwrap_or_default(), count(chars))
}

/// A thought while it is reasoned: its measure over its newest lines, which grow to a window.
pub(crate) fn thinking(
    tokens: &Tokens,
    key: &str,
    words: &str,
    took: Option<Millis>,
    window: f32,
) -> Vec<El> {
    let faint = colour(tokens.faint);
    let head = text(measured("Thinking", words, took))
        .font(META)
        .color(faint);
    let head = head.key(key).truncate();
    let lines = text(newest(pace::shown(usize::MAX, words).0))
        .key(format!("{key}.live"))
        .font(BODY);
    let lines = lines.w_full().color(faint).wrap();
    let window = col()
        .key(format!("{key}.window"))
        .w_full()
        .max_h(window * BODY.line_height)
        .clip_rounded(0.0)
        .justify_end()
        .child(lines);
    vec![head, window]
}

/// A thought as one line, which a press opens to the whole thought in place and folds again;
/// the chat pane and the document both draw it, each in its own `font`.
pub(crate) fn thought(
    tokens: &Tokens,
    pane: PaneId,
    (key, id): (&str, CallId),
    words: &str,
    (open, took): (bool, Option<Millis>),
    font: rune::TextStyle,
) -> Vec<El> {
    let (faint, held, shut) = (colour(tokens.faint), key.to_owned(), id.clone());
    let said = text(measured("Thought", words, took)).font(META);
    let face = row()
        .key(key)
        .w_full()
        .min_h(line_hit(tokens))
        .gap(5.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .label(if open {
            "Close the thought"
        } else {
            "Open the thought"
        })
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            tx.keep_on_screen(held.clone());
            toggle(win, pane, &id);
        })
        .child(text(if open { "▾" } else { "▸" }).font(META).color(faint))
        .child(said.color(faint).truncate().grow(1.0).min_w(0.0));
    // A finger closes an open thought anywhere on it: on a phone its header is far above.
    let whole = open.then(|| {
        let whole = text(words).key(format!("{key}.whole")).font(font);
        whole
            .color(faint)
            .wrap()
            .on_press(move |win: &mut Win| toggle(win, pane, &shut))
    });
    std::iter::once(face).chain(whole).collect()
}

/// Puts the tool rows gathered so far into `out` as one block with no gap between them.
pub(crate) fn flush(steps: &mut Vec<El>, out: &mut Vec<El>) {
    if !steps.is_empty() {
        out.push(col().w_full().children(std::mem::take(steps)));
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::{clean, count, marked, span, typed};

    /// Dies with "Only for this sessionReply with one word": a stored message's text parts are
    /// the person's lines, and its attached addresses are not words they typed.
    #[test]
    fn a_messages_text_parts_read_a_line_apart() {
        let parts = ["Only for this session", "Reply with one word: what is 1+1?"].join("\n");
        assert_eq!(
            typed(&parts),
            "Only for this session\nReply with one word: what is 1+1?"
        );
        assert_eq!(typed("fix it\nyi://file/src/a.rs"), "fix it");
        assert_eq!(typed("fix it yi://file/src/a.rs"), "fix it");
    }

    /// Dies with a reply's bold line drawn as body text over its section, or with one in a code
    /// block, a list or a running sentence raised, or raised before its line is over.
    #[test]
    fn a_line_that_is_only_bold_is_a_small_heading() {
        let whole = |text: &str| marked(text, false);
        assert_eq!(
            whole("**Next step**\n\nSay the word."),
            "#### Next step\n\nSay the word."
        );
        assert_eq!(whole("a\n\n**Why:**\nit"), "a\n\n#### Why:\nit");
        for same in [
            "```md\n**Next step**\n```",
            "- **Next step**",
            "  **Next step**",
            "**One** and **two**",
            "a line\n**runs on**\nto here",
            "**Title**\n---",
            "****",
        ] {
            assert_eq!(whole(same), same);
        }
        assert_eq!(marked("**Next step**", true), "**Next step**");
        assert_eq!(marked("**Next step**\n", true), "#### Next step\n");
        assert_eq!(whole("**Next step**"), "#### Next step");
    }

    /// Dies with "6." a bullet with nothing after it, or with a backslash put into code.
    #[test]
    fn a_lone_number_is_words_and_code_is_left_alone() {
        assert_eq!(marked("6.", false), "6\\.");
        assert_eq!(marked("5. five\n6.", false), "5. five\n6.");
        assert_eq!(marked("```\n\n6.\n\n```", false), "```\n\n6.\n\n```");
    }

    #[test]
    fn server_text_loses_direction_marks_and_stops_at_the_cap() -> Result<(), Box<dyn Error>> {
        let (shown, total) = clean("ab\u{202e}cd\u{7}e", 3);
        assert_eq!((shown.as_str(), total), ("abc", 5));
        // A family joined by zero-width joiners, and a Persian word that needs a non-joiner.
        let joined = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} \u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}";
        assert_eq!(clean(joined, 80).0, joined, "joiners are text, not marks");
        let (whole, n) = clean("été", 3);
        assert_eq!(
            (whole.as_str(), n),
            ("été", 3),
            "a cap counts characters, not bytes"
        );
        Ok(())
    }

    #[test]
    fn counts_and_spans_read_as_the_record_writes_them() -> Result<(), Box<dyn Error>> {
        assert_eq!(count(41_200), "41.2K");
        assert_eq!(count(612), "612");
        assert_eq!(span(3_400), "3.4 s");
        assert_eq!(span(125_000), "2m 5s");
        Ok(())
    }
}
