//! Agent events into turns, messages and tool calls.

use std::borrow::{Borrow, Cow};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem;

use serde_json::Value;
use yi_types::entry::{CustomRecord, Entry};
use yi_types::event::{AgentEvent, AssistantMessageEvent, RunEnd, Wait, apply, shown_failed};
use yi_types::json_salvage::parse_streaming_json;
pub use yi_types::message::Content;
use yi_types::message::{AgentMessage, Attribution, HostSource, UserContent, join_text};
use yi_types::recap::RecapRecord;
use yi_types::subagent::{CHILD_ENTRY, ChildExit, ChildTrail};

use crate::ids::{AgentId, EntryId, Millis};
use crate::reduce::said::ANSWER_TOOL;
use crate::reduce::step::recap::Recap;
use crate::reduce::threads::tree::Entries;
use crate::reduce::usage::Spend;
use crate::wire::frame::{Kept, MAX_FRAME};

/// Messages one transcript keeps; past it the oldest go, counted in [`Transcript::dropped`].
pub const MAX_MESSAGES: usize = 100_000;
/// Events of a kind newer than this app that one transcript keeps.
pub const MAX_UNREAD: usize = 32;
/// Characters of a message's first line used as a one-line summary.
const MAX_WORDS: usize = 200;
/// What one more content block counts for against a streaming message's size.
const BLOCK: usize = 64;

/// How much of a branch a transcript holds, and how many changes have moved it since: a pane
/// keys what it kept by this, and asks the server for the branch only while `whole` is false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Freshness {
    /// Every stored message of the branch is in: set by a replay from the branch's start and by
    /// the frame naming its leaf, cleared when a resume leaves the branch unread.
    pub whole: bool,
    /// Changes drawn since: every live event and every stored entry folded after them.
    pub revision: u64,
}

/// What one agent said and did, in order: a thread's own, or a child agent's. Messages the
/// server has stored come first, each with its entry id; those seen live and unstored follow.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    pub messages: Vec<Message>,
    /// Every tool call the messages name, by the call's id.
    pub tools: BTreeMap<CallId, ToolCall>,
    /// What holds the agent up besides the model and its tools: a retry, a compaction.
    pub wait: Option<Wait>,
    /// Why the last run ended.
    pub ended: Option<RunEnd>,
    /// Events of a kind newer than this app, as written; the oldest go first.
    pub unread: Vec<Value>,
    /// Messages let go to stay under [`MAX_MESSAGES`].
    pub dropped: u64,
    /// What the replies finished since the last whole replay have cost.
    pub since: Spend,
    /// Compactions stored on this branch, each counted once by its entry.
    pub compactions: u32,
    /// Whether the whole branch is in and how many changes have moved it since.
    pub fresh: Freshness,
    /// Tool ends taken in so far, the count each [`ToolCall::order`] is read against.
    pub ends: u64,
    /// The [`ToolCall::order`] of the last end of a tool that may have written files; 0 for none.
    pub wrote: u64,
    stored: BTreeSet<EntryId>,
    /// The messages [`Transcript::keep_branch`] hides.
    pub(super) left: Vec<Message>,
    /// The message before the reply that was being written as its stream was lost.
    cut: Option<EntryId>,
    projection_sources: BTreeMap<EntryId, EntryId>,
    /// Bytes streamed into the message being written.
    streamed: usize,
    /// The arguments of the `answer` call being written, as far as they came.
    answering: String,
}

/// One message of a transcript. A tool's result is not one: it settles its [`ToolCall`].
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// The session entry it was stored as, which rewind and fork name; none until stored.
    pub entry: Option<EntryId>,
    /// When it began: stamped here when seen live, else the server's time for its entry.
    pub at: Millis,
    /// When it was whole; none while it streams.
    pub done: Option<Millis>,
    pub body: Body,
    /// When each of its blocks of reasoning seen live began and last grew, by its place.
    pub thoughts: BTreeMap<usize, (Millis, Millis)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Message(Box<AgentMessage>),
    /// A message or entry of a kind newer than this app, as written.
    Raw(Value),
}

/// Where a tool call stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ToolState {
    /// Written by the model, not started.
    #[default]
    Queued,
    /// It waits for the user to allow it.
    Asking,
    Running,
    Done,
    /// It ran and fell short, was refused, or was never run.
    Failed,
    /// It waited on an approval this app no longer holds: asked before the app closed, and the
    /// server does not ask a new connection again.
    Lost,
}

/// The permission ask a tool call went through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    pub asked: Millis,
    pub answered: Option<Millis>,
    pub allowed: Option<bool>,
}

/// A tool call's id, as the model gave it; its result and its ask name it by this.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct CallId(String);

impl CallId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Message {
    /// How long its block `at` reasoned; none for one no stream of this app's brought.
    pub fn thought(&self, at: usize) -> Option<Millis> {
        let (from, to) = self.thoughts.get(&at)?;
        Some(Millis(to.0.saturating_sub(from.0)))
    }

    /// Whether its block `at` of `blocks` is still being reasoned: the newest of an open message.
    pub fn thinks(&self, at: usize, blocks: usize) -> bool {
        self.done.is_none() && at.saturating_add(1) == blocks
    }

    fn replies(&self) -> bool {
        matches!(&self.body, Body::Message(body) if matches!(body.as_ref(), AgentMessage::Assistant { .. }))
    }

    /// Whether it is a reply still being written.
    fn writes(&self) -> bool {
        self.done.is_none() && self.replies()
    }

    /// The bytes of the words it draws, which a pane's byte budget counts: read without building
    /// what would be drawn, so a cap costs no more than what it keeps.
    pub fn bytes(&self) -> usize {
        let Body::Message(body) = &self.body else {
            return 0;
        };
        match body.as_ref() {
            AgentMessage::User { content, .. } => match content {
                UserContent::Text(words) => words.len(),
                UserContent::Blocks(blocks) => words(blocks),
            },
            AgentMessage::Assistant { content, .. } => words(content),
            _ => 0,
        }
    }
}

fn words(blocks: &[Content]) -> usize {
    let sizes = blocks.iter().filter_map(|block| match block {
        Content::Text { text, .. } => Some(text.len()),
        Content::Thinking { thinking, .. } => Some(thinking.len()),
        Content::ToolCall { .. } | Content::Image { .. } | Content::Other(_) => None,
    });
    sizes.fold(0usize, usize::saturating_add)
}

impl Borrow<str> for CallId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCall {
    pub id: CallId,
    pub name: String,
    /// The arguments as the model wrote them.
    pub args: Value,
    pub state: ToolState,
    /// What it printed: partial while it runs, whole once it ends.
    pub output: Vec<Content>,
    /// The result's own facts as written: exit code, patch, duration.
    pub details: Value,
    pub started: Option<Millis>,
    pub ended: Option<Millis>,
    pub gate: Option<Gate>,
    /// Where its end falls among the transcript's [`Transcript::ends`]: 0 until it ends, and for
    /// a call a whole replay first brought. It orders ends whose clocks are the host's and ours.
    pub order: u64,
}

/// Strings longer than this are hashed by their length in [`ToolCall::version`].
const LONG: usize = 200;

/// A JSON value hashed for [`ToolCall::version`].
struct Shape<'a>(&'a Value);

impl Hash for Shape<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self.0 {
            Value::String(words) if words.len() > LONG => words.len().hash(state),
            Value::Array(items) => {
                items.len().hash(state);
                items.iter().for_each(|item| Shape(item).hash(state));
            }
            Value::Object(fields) => {
                fields.len().hash(state);
                for (name, value) in fields {
                    name.hash(state);
                    Shape(value).hash(state);
                }
            }
            other => other.hash(state),
        }
    }
}

/// One prompt from the user and everything the agent did in answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    /// Counted from one.
    pub number: u32,
    /// Where its messages start in [`Transcript::messages`], and how many there are.
    pub first: usize,
    pub len: usize,
    pub started: Millis,
    /// When its last message was whole; none while one streams.
    pub ended: Option<Millis>,
    /// Tool calls made in it.
    pub steps: u32,
}

/// What a stored entry said beyond the transcript itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fact {
    /// The permission ask for this tool call was answered.
    Permission(CallId),
    /// A child agent was started or ended.
    Child(Box<ChildTrail>, Millis),
    /// The host told the parent how a child ended: its name, id and exit.
    Told(Box<(String, AgentId, ChildExit)>),
    /// A stored recap of the work so far.
    Recap(Box<Recap>),
}

impl ToolCall {
    /// What it printed: its text blocks, a line apart.
    pub fn printed(&self) -> String {
        join_text(&self.output, "\n")
    }

    /// What its row shows, hashed: who it is, where it stands, its ask, and its arguments,
    /// facts and output, each long string by its length alone, which a call that ended keeps.
    pub fn version(&self) -> u64 {
        let mut state = DefaultHasher::new();
        let at = |at: Option<Millis>| at.map(|at| at.0);
        (self.id.as_str(), &self.name, self.state).hash(&mut state);
        (at(self.started), at(self.ended)).hash(&mut state);
        let gate = self.gate.map(|g| (g.asked.0, at(g.answered), g.allowed));
        (gate, Shape(&self.args), Shape(&self.details)).hash(&mut state);
        self.printed_len().hash(&mut state);
        state.finish()
    }

    /// The length of [`ToolCall::printed`] in bytes, read without joining its blocks.
    fn printed_len(&self) -> usize {
        let texts = self.output.iter().filter_map(|block| match block {
            Content::Text { text, .. } => Some(text.len()),
            _ => None,
        });
        let (blocks, bytes) = texts.fold((0usize, 0usize), |(n, sum), len| {
            (n.saturating_add(1), sum.saturating_add(len))
        });
        bytes.saturating_add(blocks.saturating_sub(1))
    }

    /// How long it ran: the server's own measure when the result carries one.
    pub fn duration(&self) -> Option<Millis> {
        let measured = self.details.get("durationMs").and_then(Value::as_u64);
        let stamped = || Some(self.ended?.0.saturating_sub(self.started?.0));
        measured.or_else(stamped).map(Millis)
    }
}

/// What one answer spent, as the server counted it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spent {
    /// Dollars.
    pub cost: f64,
    /// Tokens the model wrote.
    pub output: u64,
}

impl Message {
    /// What this message spent: an answer's usage; none for any other kind.
    pub fn spent(&self) -> Option<Spent> {
        let Body::Message(message) = &self.body else {
            return None;
        };
        let AgentMessage::Assistant { usage, .. } = message.as_ref() else {
            return None;
        };
        Some(Spent {
            cost: usage.cost.total.as_f64().unwrap_or(0.0),
            output: u64::try_from(usage.output).unwrap_or(0),
        })
    }

    /// A prompt in the requester's own words opens a turn; what the host says does not.
    pub fn opens_turn(&self) -> bool {
        match &self.body {
            Body::Message(message) => match message.as_ref() {
                AgentMessage::User {
                    attribution,
                    timestamp,
                    ..
                } => attribution.reads_as_typed(*timestamp),
                _ => false,
            },
            Body::Raw(_) => false,
        }
    }

    /// A job's or a watcher's result, which wakes a turn already answered.
    fn wakes(&self) -> bool {
        let Body::Message(body) = &self.body else {
            return false;
        };
        self.watched().is_some() || body.attribution() == Attribution::Host(HostSource::Job)
    }

    /// An answer's blocks as written, newest last; none for any other kind of message.
    pub fn blocks(&self) -> &[Content] {
        match &self.body {
            Body::Message(message) => match message.as_ref() {
                AgentMessage::Assistant { content, .. } => content.as_slice(),
                _ => &[],
            },
            Body::Raw(_) => &[],
        }
    }

    /// The ids of the tool calls it makes, read in place.
    pub fn calls(&self) -> impl Iterator<Item = &str> {
        self.blocks().iter().filter_map(|block| match block {
            Content::ToolCall { id, .. } => Some(id.as_str()),
            _ => None,
        })
    }
}

/// What a user message says, its blocks as one text; none for another role's.
pub(crate) fn words_of(message: &AgentMessage) -> Option<Cow<'_, str>> {
    let AgentMessage::User { content, .. } = message else {
        return None;
    };
    Some(match content {
        UserContent::Text(said) => said.into(),
        UserContent::Blocks(blocks) => join_text(blocks, "").into(),
    })
}

impl Transcript {
    /// The turns, found from the messages: each prompt the user typed starts one.
    pub fn turns(&self) -> Vec<Turn> {
        let mut turns: Vec<Turn> = Vec::new();
        for (index, message) in self.messages.iter().enumerate() {
            if message.opens_turn() {
                turns.push(Turn {
                    number: u32::try_from(turns.len().saturating_add(1)).unwrap_or(u32::MAX),
                    first: index,
                    len: 0,
                    started: message.at,
                    ended: None,
                    steps: 0,
                });
            }
            // What comes before the first prompt belongs to no turn.
            let Some(turn) = turns.last_mut() else {
                continue;
            };
            turn.len = turn.len.saturating_add(1);
            turn.ended = message.done;
            let steps = u32::try_from(message.calls().count()).unwrap_or(u32::MAX);
            turn.steps = turn.steps.saturating_add(steps);
        }
        turns
    }

    /// The first turn of `turns` whose messages to the newest fit `budget` bytes of drawn words;
    /// the turn being written is kept whatever it weighs.
    pub fn kept(&self, turns: &[Turn], budget: usize) -> usize {
        let mut bytes = 0usize;
        let mut kept = turns.len();
        for (at, turn) in turns.iter().enumerate().rev() {
            let words = self.words(turn);
            if at + 1 < turns.len() && bytes.saturating_add(words) > budget {
                break;
            }
            bytes = bytes.saturating_add(words);
            kept = at;
        }
        kept
    }

    /// The bytes of the words a turn draws.
    fn words(&self, turn: &Turn) -> usize {
        let end = turn.first.saturating_add(turn.len);
        let messages = self.messages.get(turn.first..end).unwrap_or_default();
        let sizes = messages.iter().map(Message::bytes);
        sizes.fold(0usize, usize::saturating_add)
    }

    /// Each fold moves the revision, so a view that keys what it drew on it draws again.
    fn moved(&mut self) {
        self.fresh.revision = self.fresh.revision.saturating_add(1);
    }

    /// The server named this branch's last stored entry: nothing of it is missing.
    pub(crate) fn complete(&mut self) {
        self.fresh.whole = true;
        self.moved();
    }

    /// A resume: the branch may have grown while nothing read it, so no more of it is known
    /// whole until the server names its end again and its pane asks for the whole of it.
    pub(crate) fn lapsed(&mut self) {
        self.fresh.whole = false;
        self.moved();
    }

    /// Its stream was lost: drops the messages seen live that no entry stored, which the replay
    /// brings. Only the reply being written stays, as far as it came, until its end does.
    pub(crate) fn lose_stream(&mut self) {
        let writes = self.messages.last().is_some_and(Message::writes);
        let mut stored = self.messages.iter().rev();
        let before = stored.find_map(|message| message.entry.clone());
        self.cut = before.filter(|_| writes);
        let kept = self.cut.is_some();
        self.messages
            .retain(|message| message.entry.is_some() || (kept && message.writes()));
        self.moved();
    }

    /// Lets the reply cut short go once what is stored after the message before it holds the
    /// whole of it, or once all is in (`ends`) and that message is not.
    pub(crate) fn rejoin(&mut self, ends: bool) {
        let Some(before) = &self.cut else {
            return;
        };
        let mut after = self.messages.iter();
        let whole = match after.any(|message| message.entry.as_ref() == Some(before)) {
            true => after.any(|message| message.entry.is_some() && message.replies()),
            false => ends,
        };
        if whole {
            self.forget_cut();
        }
    }

    /// Drops the reply cut short, whose turn is over.
    pub(crate) fn forget_cut(&mut self) {
        if self.cut.take().is_some() {
            self.messages.retain(|message| !message.writes());
            self.moved();
        }
    }

    /// Hides the stored messages off the leaf's branch, and shows those hidden before that are on
    /// it again. Their calls stay: a file one wrote is still written, and branches may share ids.
    pub(crate) fn keep_branch(&mut self, entries: &Entries) {
        let branch = entries.branch();
        let off = |message: &Message| {
            let entry = message.entry.as_ref();
            entry.is_some_and(|entry| branch.as_ref().is_some_and(|b| !b.contains(entry)))
        };
        let live = self
            .messages
            .extract_if(.., |message| message.entry.is_none());
        let live: Vec<Message> = live.collect();
        let mut all = mem::take(&mut self.left);
        if !all.is_empty() {
            all.append(&mut self.messages);
            let order = entries.order();
            all.sort_by_key(|message| {
                message
                    .entry
                    .as_ref()
                    .and_then(|entry| order.get(entry).copied())
            });
            self.messages = all;
        }
        let left = self.messages.extract_if(.., |message| off(message));
        self.left = left.collect();
        self.messages.extend(live);
        self.moved();
    }

    /// The stored user messages that begin with `text`. The server stores a prompt's
    /// blocks as one text, so a prompt with things attached begins with the words typed.
    pub(crate) fn prompted<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a EntryId> {
        self.messages.iter().filter_map(move |message| {
            let Body::Message(body) = &message.body else {
                return None;
            };
            let said = words_of(body)?.starts_with(text);
            message.entry.as_ref().filter(|_| said)
        })
    }

    /// The first line of the last thing the agent said: what a finished thread is known by.
    pub fn last_words(&self) -> Option<String> {
        self.messages.iter().rev().find_map(|message| {
            let Body::Message(body) = &message.body else {
                return None;
            };
            let AgentMessage::Assistant { content, .. } = body.as_ref() else {
                return None;
            };
            let line = content.iter().rev().find_map(|block| match block {
                Content::Text { text, .. } => text.lines().find(|line| !line.trim().is_empty()),
                _ => None,
            })?;
            Some(line.chars().take(MAX_WORDS).collect())
        })
    }

    /// The call `id`, made if this is the first that is heard of it.
    fn call(&mut self, id: String, name: &str) -> &mut ToolCall {
        let call = self
            .tools
            .entry(CallId(id))
            .or_insert_with_key(|id| ToolCall {
                id: id.clone(),
                ..ToolCall::default()
            });
        if call.name.is_empty() {
            name.clone_into(&mut call.name);
        }
        call
    }

    /// Notes the calls an assistant message makes, so each has a row before it runs.
    fn name_calls(&mut self, message: &AgentMessage) {
        let AgentMessage::Assistant { content, .. } = message else {
            return;
        };
        for block in content {
            if let Content::ToolCall {
                id,
                name,
                arguments,
                ..
            } = block
            {
                self.call(id.clone(), name).args = Value::Object(arguments.clone());
            }
        }
    }

    /// A call's result, from the event that ends it or the message that stores it.
    fn settle(&mut self, id: String, name: &str, result: Settled, at: Millis) {
        let next = self.ends.saturating_add(1);
        let call = self.call(id, name);
        let first = call.ended.is_none();
        if first {
            call.order = next;
        }
        call.state = if shown_failed(result.failed, &result.details) {
            ToolState::Failed
        } else {
            ToolState::Done
        };
        call.output = result.output;
        let writes = first && yi_types::event::writes(&call.name, &result.details);
        call.details = result.details;
        call.ended.get_or_insert(at);
        if first {
            self.ends = next;
        }
        if writes {
            self.wrote = next;
        }
    }

    /// Folds one event of this agent's own stream.
    pub(crate) fn event(&mut self, event: AgentEvent, at: Millis) {
        self.moved();
        match event {
            AgentEvent::MessageStart { message } => self.start(message, at),
            AgentEvent::MessageUpdate {
                assistant_message_event,
            } => self.grow(&assistant_message_event, at),
            AgentEvent::MessageEnd { message } => self.end(message, at),
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                let call = self.call(tool_call_id, &tool_name);
                call.args = args;
                call.state = ToolState::Running;
                call.started.get_or_insert(at);
            }
            AgentEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                partial_result,
                ..
            } => {
                let call = self.call(tool_call_id, &tool_name);
                call.output = partial_result.content;
                call.started.get_or_insert(at);
                if call.state == ToolState::Queued {
                    call.state = ToolState::Running;
                }
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
            } => {
                let result = Settled {
                    output: result.content,
                    details: result.details,
                    failed: is_error,
                };
                self.settle(tool_call_id, &tool_name, result, at);
            }
            AgentEvent::PermissionRequested { tool_call_id, .. } => {
                self.gate(&tool_call_id, None, at);
            }
            AgentEvent::PermissionResolved {
                tool_call_id,
                allowed,
            } => {
                self.gate(&tool_call_id, Some(allowed), at);
            }
            AgentEvent::Wait { wait } => self.wait = wait,
            AgentEvent::AgentStart => (self.ended, self.wait) = (None, None),
            AgentEvent::AgentEnd { reason, .. } => (self.ended, self.wait) = (reason, None),
            AgentEvent::TurnStart
            | AgentEvent::TurnEnd { .. }
            | AgentEvent::ChildUpdate { .. }
            | AgentEvent::LandingState { .. }
            | AgentEvent::Other(_) => {}
        }
    }

    /// Folds one event of a child's stream. Incident: a child adopted mid-answer never sent
    /// that answer's start, and no stored entry follows a child's stream: its end brings it.
    pub(crate) fn child_event(&mut self, event: AgentEvent, at: Millis) {
        if let AgentEvent::MessageEnd { message } = &event
            && !self.open_as(message)
        {
            self.start(message.clone(), at);
        }
        self.event(event, at);
    }

    /// Whether the newest message is still open, and of `message`'s kind.
    fn open_as(&self, message: &AgentMessage) -> bool {
        self.messages.last().is_some_and(|last| {
            last.done.is_none()
                && matches!(&last.body, Body::Message(open)
                    if mem::discriminant(open.as_ref()) == mem::discriminant(message))
        })
    }

    /// Keeps an event this build has no type for, as written.
    pub(crate) fn keep(&mut self, raw: Value) {
        if self.unread.len() >= MAX_UNREAD {
            self.unread.remove(0);
        }
        self.moved();
        self.unread.push(raw);
    }

    /// Notes that the call `id` waits on an ask, or how the ask went; false if the call is
    /// not one of this transcript's, as when a child agent made it.
    pub(crate) fn gate(&mut self, id: &str, allowed: Option<bool>, at: Millis) -> bool {
        let Some(call) = self.tools.get_mut(id) else {
            return false;
        };
        let known = call.gate.filter(|gate| gate.allowed.is_some());
        call.gate = known.or(Some(Gate {
            asked: call.gate.map_or(at, |gate| gate.asked),
            answered: allowed.map(|_| at),
            allowed,
        }));
        let waits = matches!(
            call.state,
            ToolState::Queued | ToolState::Running | ToolState::Lost
        );
        match allowed {
            None if waits => call.state = ToolState::Asking,
            // A denied call stays as it is until its result says it failed.
            Some(true) if call.state == ToolState::Asking => call.state = ToolState::Running,
            None | Some(_) => {}
        }
        self.moved();
        true
    }

    fn start(&mut self, message: AgentMessage, at: Millis) {
        if matches!(message, AgentMessage::ToolResult { .. }) {
            return;
        }
        // The host died with the reply cut short: nothing else would end it.
        self.forget_cut();
        self.streamed = 0;
        self.messages.push(Message {
            entry: None,
            at,
            done: None,
            body: Body::Message(Box::new(message)),
            thoughts: BTreeMap::new(),
        });
        self.trim();
    }

    fn grow(&mut self, event: &AssistantMessageEvent, at: Millis) {
        // Words of it were missed, so the next ones would join the wrong place.
        if self.cut.is_some() {
            return;
        }
        let Some(Message {
            done: None,
            body: Body::Message(message),
            thoughts,
            ..
        }) = self.messages.last_mut()
        else {
            return;
        };
        if let AssistantMessageEvent::ThinkingStart { content_index, .. }
        | AssistantMessageEvent::ThinkingDelta { content_index, .. } = event
        {
            thoughts.entry(*content_index).or_insert((at, at)).1 = at;
        }
        // The final reply is written in this call: its words are read as they come.
        if let AssistantMessageEvent::ToolCallDelta {
            content_index,
            delta,
        } = event
            && let AgentMessage::Assistant { content, .. } = message.as_mut()
            && let Some(Content::ToolCall {
                name, arguments, ..
            }) = content.get_mut(*content_index)
            && name == ANSWER_TOOL
        {
            let grown = self.streamed.saturating_add(delta.len());
            if u64::try_from(grown).is_ok_and(|grown| grown <= MAX_FRAME) {
                self.streamed = grown;
                self.answering.push_str(delta);
                // ponytail: reads the whole call again each time, for a reply is a few KB.
                *arguments = parse_streaming_json(&self.answering);
            }
            return;
        }
        if matches!(event, AssistantMessageEvent::ToolCallStart { .. }) {
            self.answering.clear();
        }
        let grows = match event {
            AssistantMessageEvent::TextDelta { delta, .. }
            | AssistantMessageEvent::ThinkingDelta { delta, .. } => delta.len(),
            AssistantMessageEvent::TextStart { .. }
            | AssistantMessageEvent::ThinkingStart { .. }
            | AssistantMessageEvent::ToolCallStart { .. }
            | AssistantMessageEvent::ToolCallEnd { .. } => BLOCK,
            AssistantMessageEvent::Start { .. }
            | AssistantMessageEvent::TextEnd { .. }
            | AssistantMessageEvent::ThinkingEnd { .. }
            | AssistantMessageEvent::ToolCallDelta { .. }
            | AssistantMessageEvent::Waiting { .. }
            | AssistantMessageEvent::Done { .. }
            | AssistantMessageEvent::Error { .. } => 0,
        };
        // Invariant: a message's end must fit one frame, so a stream past that is not one.
        let grown = self.streamed.saturating_add(grows);
        if u64::try_from(grown).is_ok_and(|grown| grown <= MAX_FRAME) {
            self.streamed = grown;
            apply(message, event);
        }
    }

    fn end(&mut self, message: AgentMessage, at: Millis) {
        if let AgentMessage::Custom {
            custom_type,
            details: Some(data),
            ..
        } = &message
            && custom_type == "answer_projection"
        {
            self.projection(data);
            return;
        }
        if let AgentMessage::ToolResult {
            tool_call_id,
            tool_name,
            content,
            details,
            is_error,
            ..
        } = message
        {
            let result = Settled {
                output: content,
                details: details.unwrap_or_default(),
                failed: is_error,
            };
            return self.settle(tool_call_id, &tool_name, result, at);
        }
        self.name_calls(&message);
        // A message whose start was not seen is brought whole by the entry stored for it.
        if self.open_as(&message)
            && let Some(last) = self.messages.last_mut()
        {
            self.since.add(&message);
            last.body = Body::Message(Box::new(message));
            last.done = Some(at);
            self.cut = None;
        }
    }

    /// Takes in one stored entry: a message joins the transcript once, under its entry id.
    /// `fresh` says the server just stored it, so a reply not seen live is new spending.
    pub(crate) fn absorb(&mut self, entry: Kept<Entry>, fresh: bool) -> Option<Fact> {
        self.moved();
        let entry = match entry {
            Kept::Known(entry) => entry,
            Kept::Raw(raw) => {
                let id = raw.get("id").and_then(Value::as_str).map(EntryId::new);
                let at = raw.get("timestamp").and_then(Value::as_u64).unwrap_or(0);
                self.store(id?, Body::Raw(raw), Millis(at), false);
                return None;
            }
        };
        let at = Millis(entry.timestamp());
        match entry {
            Entry::Message { id, message, .. } => match message {
                AgentMessage::Custom {
                    custom_type,
                    details: Some(data),
                    ..
                } if custom_type == "answer_projection" => {
                    self.projection(&data);
                }
                AgentMessage::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    details,
                    is_error,
                    ..
                } => {
                    let result = Settled {
                        output: content,
                        details: details.unwrap_or_default(),
                        failed: is_error,
                    };
                    self.settle(tool_call_id, &tool_name, result, at);
                }
                message => {
                    self.name_calls(&message);
                    let told = crate::reduce::agents::told(&message);
                    self.store(
                        EntryId::new(id),
                        Body::Message(Box::new(message)),
                        at,
                        fresh,
                    );
                    return told.map(|told| Fact::Told(Box::new(told)));
                }
            },
            Entry::Custom {
                custom_type,
                data: Some(data),
                ..
            } => return self.custom(&custom_type, data, at),
            Entry::Other(_) => {
                let id = EntryId::new(entry.id());
                if let Ok(raw) = serde_json::to_value(&entry) {
                    self.store(id, Body::Raw(raw), at, false);
                }
            }
            Entry::Compaction { id, .. } => {
                if self.stored.insert(EntryId::new(id)) {
                    self.compactions = self.compactions.saturating_add(1);
                }
            }
            Entry::Custom { data: None, .. }
            | Entry::ModelChange { .. }
            | Entry::ThinkingLevelChange { .. }
            | Entry::ActiveToolsChange { .. }
            | Entry::BranchSummary { .. } => {}
        }
        None
    }

    fn projection(&mut self, data: &Value) {
        let Some(target) = data.get("target").and_then(Value::as_str) else {
            return;
        };
        let Some(candidate) = data.get("candidate").and_then(Value::as_str) else {
            return;
        };
        let Some(base) = data.get("base").and_then(Value::as_str) else {
            return;
        };
        let outcome = data.get("outcome").and_then(Value::as_str).unwrap_or("");
        let target_id = EntryId::new(target);
        let current = self
            .projection_sources
            .get(&target_id)
            .cloned()
            .unwrap_or_else(|| target_id.clone());
        if current != EntryId::new(base) {
            return;
        }
        let candidate_id = EntryId::new(candidate);
        let candidate_index = self
            .messages
            .iter()
            .position(|message| message.entry.as_ref() == Some(&candidate_id));
        if outcome == "candidate" {
            self.projection_sources.insert(target_id, candidate_id);
            return;
        }
        if outcome == "revised" {
            let Some(index) = candidate_index else {
                return;
            };
            let body = self.messages[index].body.clone();
            let done = self.messages[index].done;
            let Some(at) = self
                .messages
                .iter()
                .position(|message| message.entry.as_ref() == Some(&target_id))
            else {
                return;
            };
            // Incident: older sessions recorded a wake's note as a revision, and it hid the
            // answer; after a wake only a revision marked `edited` takes the answer's place.
            let edited = data.get("edited").and_then(Value::as_bool) == Some(true);
            let woken = (self.messages.get(at..index).unwrap_or_default())
                .iter()
                .any(Message::wakes);
            if let Some(target) = self.messages.get_mut(at).filter(|_| edited || !woken) {
                (target.body, target.done) = (body, done);
            }
            self.projection_sources.insert(target_id, candidate_id);
        }
        if matches!(outcome, "revised" | "unchanged")
            && let Some(index) = candidate_index
        {
            self.messages.remove(index);
        }
    }

    fn custom(&mut self, kind: &str, data: Value, at: Millis) -> Option<Fact> {
        if kind == CHILD_ENTRY {
            return serde_json::from_value(data)
                .ok()
                .map(|trail| Fact::Child(Box::new(trail), at));
        }
        if kind == RecapRecord::TYPE {
            return Recap::stored(data, at).map(|recap| Fact::Recap(Box::new(recap)));
        }
        if kind != "permission" {
            return None;
        }
        let call = data.get("toolCallId")?.as_str()?;
        let allowed = data.get("allowed")?.as_bool()?;
        // Only the answer is stored: the ask began once the call was made and the answer
        // before it was given, since calls are asked one at a time.
        let made = self
            .messages
            .iter()
            .rev()
            .find(|m| m.calls().any(|id| id == call));
        let made = made.map(|m| m.at);
        let before = self.tools.values().filter_map(|c| c.gate?.answered);
        let from = before.filter(|t| *t <= at).chain(made).max().unwrap_or(at);
        if let Some(open) = self.tools.get_mut(call).filter(|c| c.gate.is_none()) {
            open.gate = Some(Gate {
                asked: from,
                answered: None,
                allowed: None,
            });
        }
        self.gate(call, Some(allowed), at);
        Some(Fact::Permission(CallId::new(call)))
    }

    /// Puts a stored message in: once, as the live message it is, or before the unstored ones.
    fn store(&mut self, entry: EntryId, body: Body, at: Millis, fresh: bool) {
        if !self.stored.insert(entry.clone()) {
            return;
        }
        let unstored = self
            .messages
            .iter()
            .rposition(|message| message.entry.is_some())
            .map_or(0, |last| last.saturating_add(1));
        let live = self
            .messages
            .iter_mut()
            .skip(unstored)
            .find(|message| message.done.is_some() && message.body == body);
        match live {
            Some(live) => live.entry = Some(entry),
            None => {
                if let (true, Body::Message(message)) = (fresh, &body) {
                    self.since.add(message);
                }
                let stored = Message {
                    entry: Some(entry),
                    at,
                    done: Some(at),
                    body,
                    thoughts: BTreeMap::new(),
                };
                self.messages.insert(unstored, stored);
                self.trim();
            }
        }
    }

    /// Starts over from the branch as the server stored it, keeping what only this app
    /// measured: when a message was seen and where an unfinished call stands.
    pub(crate) fn rebuild(&mut self, entries: Vec<Kept<Entry>>) -> Vec<Fact> {
        let old = mem::take(self);
        (self.wait, self.ended, self.dropped) = (old.wait, old.ended, old.dropped);
        self.unread = old.unread;
        self.fresh = Freshness {
            whole: true,
            revision: old.fresh.revision.saturating_add(1),
        };
        let facts = entries
            .into_iter()
            .filter_map(|entry| self.absorb(entry, false))
            .collect();
        let writing = old.messages.last().filter(|_| old.cut.is_some());
        self.messages.extend(writing.cloned());
        self.cut = old.cut;
        let seen: BTreeMap<&EntryId, &Message> = old
            .messages
            .iter()
            .filter_map(|message| Some((message.entry.as_ref()?, message)))
            .collect();
        for message in &mut self.messages {
            let stamps = message.entry.as_ref().and_then(|entry| seen.get(entry));
            if let Some(was) = stamps {
                (message.at, message.done) = (was.at, was.done);
                message.thoughts.clone_from(&was.thoughts);
            }
        }
        self.ends = old.ends;
        self.tools.values_mut().for_each(|call| call.order = 0);
        for (id, was) in old.tools {
            let Some(call) = self.tools.get_mut(&id) else {
                continue;
            };
            call.order = match (was.ended, call.ended) {
                (None, Some(_)) => {
                    self.ends = self.ends.saturating_add(1);
                    self.ends
                }
                _ => was.order,
            };
            call.started = was.started.or(call.started);
            call.gate = was.gate.or(call.gate);
            match call.ended {
                Some(_) => call.ended = was.ended.or(call.ended),
                None => (call.state, call.output) = (was.state, was.output),
            }
        }
        let writers = self
            .tools
            .values()
            .filter(|c| yi_types::event::writes(&c.name, &c.details));
        self.wrote = writers.map(|call| call.order).max().unwrap_or(0);
        facts
    }

    /// Lets the oldest messages go once there are too many, with the calls they made. They
    /// go a batch at a time, so a long transcript is not shifted once for every message.
    fn trim(&mut self) {
        if self.messages.len() <= MAX_MESSAGES {
            return;
        }
        let over = self.messages.len().saturating_sub(MAX_MESSAGES);
        let batch = over.saturating_add(MAX_MESSAGES / 16);
        let gone: Vec<Message> = self.messages.drain(..batch).collect();
        for message in &gone {
            for call in message.calls() {
                self.tools.remove(call);
            }
            if let Some(entry) = &message.entry {
                self.stored.remove(entry);
            }
        }
        self.dropped = self
            .dropped
            .saturating_add(u64::try_from(gone.len()).unwrap_or(u64::MAX));
    }
}

/// A tool call's result, whichever frame brought it.
struct Settled {
    output: Vec<Content>,
    details: Value,
    failed: bool,
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use yi_types::message::{AgentMessage, UserContent};

    use super::{MAX_MESSAGES, Transcript};
    use crate::ids::Millis;
    use yi_types::event::AgentEvent;

    #[test]
    fn an_answer_says_what_it_cost_and_how_much_it_wrote() -> Result<(), Box<dyn Error>> {
        const ANSWER: &str = r#"{"role":"assistant","content":[],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-5-5","usage":{"input":0,"output":612,"cacheRead":0,"cacheWrite":0,"totalTokens":612,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0.38}},"stopReason":"stop","timestamp":0}"#;
        let of = |message: AgentMessage| super::Message {
            entry: None,
            at: Millis(0),
            done: None,
            body: super::Body::Message(Box::new(message)),
            thoughts: super::BTreeMap::new(),
        };
        let spent = of(serde_json::from_str(ANSWER)?).spent();
        let spent = spent.ok_or("an answer has usage")?;
        assert_eq!((spent.output, spent.cost), (612, 0.38));
        let prompt = AgentMessage::user_input(UserContent::Text("hi".to_owned()), 0);
        assert_eq!(of(prompt).spent(), None, "a prompt spends nothing");
        Ok(())
    }

    #[test]
    fn a_transcript_lets_its_oldest_messages_go_at_the_cap() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        let prompt = |n: usize| AgentMessage::user_input(UserContent::Text(n.to_string()), 0);
        for n in 0..=MAX_MESSAGES {
            let message = prompt(n);
            transcript.event(AgentEvent::MessageStart { message }, Millis(1));
            let message = prompt(n);
            transcript.event(AgentEvent::MessageEnd { message }, Millis(2));
        }
        let (kept, dropped) = (transcript.messages.len(), transcript.dropped);
        assert!(kept <= MAX_MESSAGES, "{kept} messages are kept");
        assert!(dropped > 0, "nothing went at the cap");
        let all = u64::try_from(MAX_MESSAGES + 1)?;
        assert_eq!(
            u64::try_from(kept)? + dropped,
            all,
            "each one is kept or counted"
        );
        let first = transcript.messages.first().ok_or("no message")?;
        let oldest = prompt(usize::try_from(dropped)?);
        assert_eq!(
            first.body,
            super::Body::Message(Box::new(oldest)),
            "the oldest messages are the ones that went"
        );
        Ok(())
    }
    fn reconciled_assistant(
        id: &str,
        text: &str,
        seq: u64,
    ) -> Result<yi_types::entry::Entry, Box<dyn Error>> {
        Ok(yi_types::entry::Entry::Message {
            id: id.to_owned(),
            message: serde_json::from_value(serde_json::json!({
                "role": "assistant", "content": [{"type": "text", "text": text}],
                "api": "faux", "provider": "faux", "model": "faux-1",
                "stopReason": "stop", "timestamp": seq,
                "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                    "totalTokens": 0, "unknown": false,
                    "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}}
            }))?,
            terminate: None,
            parent_id: None,
            seq,
            timestamp: seq,
        })
    }

    fn reconciled_projection(
        target: &str,
        candidate: &str,
        outcome: &str,
        seq: u64,
    ) -> yi_types::entry::Entry {
        yi_types::entry::Entry::Message {
            id: format!("projection-{seq}"),
            message: AgentMessage::Custom {
                custom_type: "answer_projection".to_owned(),
                content: UserContent::Text(String::new()),
                display: false,
                details: Some(
                    serde_json::json!({"target": target, "base": target, "candidate": candidate, "outcome": outcome}),
                ),
                timestamp: seq,
            },
            terminate: None,
            parent_id: None,
            seq,
            timestamp: seq,
        }
    }

    fn reconciled_body_text(transcript: &Transcript) -> String {
        match &transcript.messages[0].body {
            super::Body::Message(message) => message.plain_text(),
            super::Body::Raw(_) => String::new(),
        }
    }

    #[test]
    fn a_reconciled_answer_replaces_the_target_body() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        for entry in [
            reconciled_assistant("first", "The count is 336.", 1)?,
            reconciled_projection("first", "first", "candidate", 2),
            reconciled_assistant("second", "The count is 356.", 3)?,
            reconciled_projection("first", "second", "revised", 4),
        ] {
            transcript.absorb(super::Kept::Known(entry), false);
        }
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(reconciled_body_text(&transcript), "The count is 356.");
        Ok(())
    }

    /// Dies with the note a wake left drawn over the answer it followed: only an edit of the
    /// answer takes its place, and a session recorded before edits were marked shows its answer.
    #[test]
    fn a_note_after_a_wake_never_covers_the_answer() -> Result<(), Box<dyn Error>> {
        for (edited, shown) in [
            (false, "The count is 336.\nThe scan runs."),
            (true, "The scan ended."),
        ] {
            let mut transcript = Transcript::default();
            let mut record = reconciled_projection("first", "second", "revised", 5);
            if let yi_types::entry::Entry::Message {
                message:
                    AgentMessage::Custom {
                        details: Some(details),
                        ..
                    },
                ..
            } = &mut record
                && edited
            {
                details["edited"] = serde_json::json!(true);
            }
            let job = yi_types::entry::Entry::Message {
                id: "job".to_owned(),
                message: AgentMessage::host_text(
                    yi_types::message::HostSource::Job,
                    "<async_result job=\"7\">job 7 finished (exit 0): grep</async_result>",
                    3,
                ),
                terminate: None,
                parent_id: None,
                seq: 3,
                timestamp: 3,
            };
            for entry in [
                reconciled_assistant("first", "The count is 336.\nThe scan runs.", 1)?,
                reconciled_projection("first", "first", "candidate", 2),
                job,
                reconciled_assistant("second", "The scan ended.", 4)?,
                record,
            ] {
                transcript.absorb(super::Kept::Known(entry), false);
            }
            assert_eq!(transcript.messages.len(), 2, "the answer and the job");
            assert_eq!(reconciled_body_text(&transcript), shown);
        }
        Ok(())
    }

    #[test]
    fn an_unchanged_candidate_leaves_no_second_answer() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        for entry in [
            reconciled_assistant("first", "The count is 336.", 1)?,
            reconciled_projection("first", "first", "candidate", 2),
            reconciled_assistant("second", "The count is 336.", 3)?,
            reconciled_projection("first", "second", "unchanged", 4),
        ] {
            transcript.absorb(super::Kept::Known(entry), false);
        }
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(reconciled_body_text(&transcript), "The count is 336.");
        Ok(())
    }

    fn reconciled_projection_from(
        target: &str,
        base: &str,
        candidate: &str,
        outcome: &str,
        seq: u64,
    ) -> yi_types::entry::Entry {
        yi_types::entry::Entry::Message {
            id: format!("projection-{seq}"),
            message: AgentMessage::Custom {
                custom_type: "answer_projection".to_owned(),
                content: UserContent::Text(String::new()),
                display: false,
                details: Some(serde_json::json!({
                    "target": target,
                    "base": base,
                    "candidate": candidate,
                    "outcome": outcome,
                })),
                timestamp: seq,
            },
            terminate: None,
            parent_id: None,
            seq,
            timestamp: seq,
        }
    }

    #[test]
    fn duplicate_projection_records_apply_once() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        for entry in [
            reconciled_assistant("first", "The count is 336.", 1)?,
            reconciled_projection("first", "first", "candidate", 2),
            reconciled_assistant("second", "The count is 356.", 3)?,
            reconciled_projection("first", "second", "revised", 4),
            reconciled_projection("first", "second", "revised", 4),
        ] {
            transcript.absorb(super::Kept::Known(entry), false);
        }
        assert_eq!(transcript.messages.len(), 1);
        assert_eq!(reconciled_body_text(&transcript), "The count is 356.");
        Ok(())
    }

    #[test]
    fn a_missing_target_leaves_the_candidate_visible() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        for entry in [
            reconciled_assistant("first", "The count is 336.", 1)?,
            reconciled_projection("first", "first", "candidate", 2),
            reconciled_assistant("second", "The count is 356.", 3)?,
            reconciled_projection_from("missing", "first", "second", "revised", 4),
        ] {
            transcript.absorb(super::Kept::Known(entry), false);
        }
        assert_eq!(transcript.messages.len(), 2);
        Ok(())
    }

    #[test]
    fn a_stale_projection_does_not_replace_the_current_answer() -> Result<(), Box<dyn Error>> {
        let mut transcript = Transcript::default();
        for entry in [
            reconciled_assistant("first", "The count is 336.", 1)?,
            reconciled_projection("first", "first", "candidate", 2),
            reconciled_assistant("second", "The count is 356.", 3)?,
            reconciled_projection("first", "second", "revised", 4),
            reconciled_assistant("third", "The count is 357.", 5)?,
            reconciled_projection_from("first", "first", "third", "revised", 6),
        ] {
            transcript.absorb(super::Kept::Known(entry), false);
        }
        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(reconciled_body_text(&transcript), "The count is 356.");
        Ok(())
    }

    #[test]
    fn a_pane_budget_keeps_the_newest_turns_and_the_one_being_written() -> Result<(), Box<dyn Error>>
    {
        let mut transcript = Transcript::default();
        let words = |n: usize| AgentMessage::user_input(UserContent::Text("x".repeat(n)), 0);
        for _ in 0..3 {
            let message = words(100);
            transcript.event(AgentEvent::MessageStart { message }, Millis(1));
            let message = words(100);
            transcript.event(AgentEvent::MessageEnd { message }, Millis(2));
        }
        let turns = transcript.turns();
        assert_eq!(turns.len(), 3, "a prompt opens a turn");
        let first = transcript.messages.first().ok_or("no message")?;
        assert_eq!(first.bytes(), 100, "the words a message draws");
        assert_eq!(transcript.kept(&turns, 300), 0, "at the budget, every turn");
        let past = transcript.kept(&turns, 299);
        assert_eq!(past, 1, "one byte past it, the oldest turn goes");
        let writing = transcript.kept(&turns, 1);
        assert_eq!(
            writing, 2,
            "the turn being written stays whatever it weighs"
        );
        Ok(())
    }

    /// Dies when a tool's end is ordered by the clock that stamped it: history the host stored an
    /// hour ahead of this app must not hide an end seen live after it.
    #[test]
    fn tool_ends_are_ordered_as_they_arrive_whatever_clock_stamped_them()
    -> Result<(), Box<dyn Error>> {
        let ahead = 1_788_000_000_000 + 3_600_000;
        let stored = |id: &str, call: &str, at: u64| {
            let message = serde_json::json!({"role": "toolResult", "toolCallId": call, "toolName": "edit",
                "content": [], "isError": false, "timestamp": at});
            let entry = serde_json::json!({"type": "message", "id": id, "parentId": null, "seq": 1,
                "timestamp": at, "message": message});
            crate::wire::frame::Kept::read(entry)
        };
        let mut transcript = Transcript::default();
        transcript.absorb(stored("e1", "host", ahead), false);
        let message: AgentMessage = serde_json::from_value(
            serde_json::json!({"role": "toolResult",
            "toolCallId": "live", "toolName": "edit", "content": [], "isError": false, "timestamp": 5}),
        )?;
        transcript.event(AgentEvent::MessageEnd { message }, Millis(5));
        let order = |t: &Transcript, id: &str| t.tools.get(id).map(|call| call.order);
        assert_eq!(
            (order(&transcript, "host"), order(&transcript, "live")),
            (Some(1), Some(2))
        );
        assert_eq!(transcript.wrote, 2, "the live edit is the last write");
        let replay = vec![
            stored("e1", "host", ahead),
            stored("e2", "live", 5),
            stored("e3", "old", 1),
        ];
        transcript.rebuild(replay);
        let orders = ["host", "live", "old"].map(|id| order(&transcript, id));
        assert_eq!(
            orders,
            [Some(1), Some(2), Some(0)],
            "a replay keeps orders; history brings none"
        );
        assert_eq!((transcript.ends, transcript.wrote), (2, 2));
        let message: AgentMessage = serde_json::from_value(
            serde_json::json!({"role": "toolResult",
            "toolCallId": "look", "toolName": "read", "content": [], "isError": false, "timestamp": 6}),
        )?;
        transcript.event(AgentEvent::MessageEnd { message }, Millis(6));
        assert_eq!(
            (transcript.ends, transcript.wrote),
            (3, 2),
            "a read is an end, not a write"
        );
        Ok(())
    }
}
