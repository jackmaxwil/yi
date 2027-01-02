//! What the app knows from the server.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize as _;
use serde_json::Value;
use yi_types::config::RewriteLength;
use yi_types::manage::ManageRow;
use yi_types::settings::{SettingKind, SettingRow};
use yi_types::settle::BringAsk;

use crate::address::thing::Thing;
use crate::address::uri::Address;
use crate::ids::{AgentId, EntryId, Millis, ThreadId};
use crate::reduce::approvals::Ask;
use crate::reduce::benches::Benches;
use crate::reduce::chime::Typed;
use crate::reduce::commits::{CommitAsk, Commits};
use crate::reduce::debug::Debugs;
use crate::reduce::drafts::{Brings, DraftId, Drafts, MergeAsk, Merges};
use crate::reduce::jobs::watch::{Watch, Watched};
use crate::reduce::langs::Langs;
use crate::reduce::past::{Pasts, WHY};
use crate::reduce::pointed::handoff::Handoff;
use crate::reduce::said::Block;
use crate::reduce::searches::Searches;
use crate::reduce::step::{commands::blocks, put_back};
use crate::reduce::threads::{Ledger, Run, Thread};
use crate::wire::event::Down;
use crate::wire::frame::{Kept, Refusal};
use crate::wire::replay::Sync;
use crate::wire::request::{self, Request, RequestId};

/// Failures the model keeps; the oldest go first.
pub const MAX_FAILURES: usize = 32;

/// One local engine: its plugin name, its state (`serving`, `stopped`, `not installed`, …) and
/// the model it serves or will serve.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocalEngine {
    pub engine: String,
    pub state: String,
    pub model: Option<String>,
}

/// Everything folded from Yi's server: the threads, the asks, Yi's settings, and what this
/// app has asked and not yet heard back on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Wire {
    /// Where the socket to the server stands.
    pub link: Link,
    /// The host the link reaches when it is another machine, as [`crate::wire::client::Link::far`]
    /// names it; none for this machine's own daemon.
    pub far: Option<String>,
    /// The machine the sessions run on when it is not the one this app runs on: a far host, or
    /// the Mac a phone joined. Its folders are named and typed here, never looked for.
    pub host: Option<String>,
    /// The panels a host fills for an app that reads nothing itself, a phone's far sources; none
    /// for an app that reads its own.
    pub served: Option<Vec<crate::pane::PaneKind>>,
    /// The threads one list of their folder left out, with that folder: gone once the next does too.
    pub(crate) missed: BTreeMap<ThreadId, String>,
    /// Every thread the server lists or this app opened.
    pub threads: BTreeMap<ThreadId, Thread>,
    /// The threads their own folder's list stopped naming: deleted, not only idle.
    pub gone: BTreeSet<ThreadId>,
    /// What was attached to a prompt and the thread it went to, until the app notes it beside a
    /// picture it keeps: a picture sent whole is named in its message by its label alone.
    pub sent: Vec<(Address, ThreadId)>,
    /// Permission asks waiting on the user, oldest first.
    pub asks: Vec<Ask>,
    /// Yi's own settings, as the server last sent them.
    pub settings: Vec<Kept<SettingRow>>,
    /// The Plugins and MCP rows, as the server last sent them.
    pub manage: Vec<Kept<ManageRow>>,
    /// Each local inference engine as `_yi/local` last answered, and that verb's own words.
    pub local: Vec<LocalEngine>,
    pub local_said: Option<String>,
    /// Why Yi refused the last change to a setting, a plugin or a server; gone with the next ask.
    pub settings_refused: Option<String>,
    /// The one secret being asked for, by `/secret`.
    pub secret: Option<Secret>,
    /// The skills last read, for the `$` list.
    pub skills: Option<Skills>,
    /// The usage limits being shown, by `/quota`.
    pub limits: Option<Limits>,
    /// The watchers being shown, by `/watch`.
    pub watching: Option<Watching>,
    /// The update of Yi asked for from here, running or over.
    pub update: Option<Updating>,
    /// The square code the daemon last minted for a phone, or its refusal in its own words.
    pub square: Option<Result<crate::wire::PairSquareResult, String>>,
    /// The request that drew `square`: the daemon's end notice for another code leaves it.
    pub square_asked: Option<RequestId>,
    /// The last requests that got no result, oldest first.
    pub failures: Vec<Failure>,
    /// Lines from the server that were not frames.
    pub dropped: u64,
    /// The server has answered a thread list: an empty one now means it has none.
    pub listed: bool,
    /// The options New chat picked, `(option, value)`: the next new thread is set to them.
    pub starting: Vec<(String, String)>,
    /// The option values the server's last `session/new` answered with, before any pick.
    pub defaults: Vec<(String, String)>,
    /// New chat's checkout, `(project, path)`: [`crate::reduce::step::commands::CHECKOUT`].
    pub checkout: Option<(String, String)>,
    /// New chat's pick on the improve control: a length, or `None` for off; unpicked, the
    /// server's own length.
    pub improve: Option<Option<RewriteLength>>,
    /// Files being edited, their unsaved text with them.
    pub drafts: Drafts,
    pub benches: Benches,
    /// Each thread's debugger, as the server last told it.
    pub debugs: Debugs,
    /// Each checkout's merge of the branch it began from.
    pub brings: Brings,
    /// Each checkout's merge into its project folder.
    pub merges: Merges,
    /// A folder's branches moved here, so what is listed of its changes is read again.
    pub(crate) changed: bool,
    /// Files' timelines that show.
    pub pasts: Pasts,
    /// Language help in the files on screen.
    pub langs: Langs,
    pub searches: Searches,
    /// Each thread's uncommitted work, what of it is ticked and how its last commit went.
    pub commits: Commits,
    pub(crate) pending: BTreeMap<RequestId, Pending>,
    /// Prompts whose answer the connection lost: the server may hold them, so they wait.
    pub(crate) held: Vec<Held>,
    /// Prompts typed while their thread was busy, sent one at a time once it is free.
    pub(crate) later: Vec<Later>,
    /// Prompts typed into a running turn, which reads each at its next step: until it shows one
    /// they can be taken back.
    pub(crate) steered: Vec<Held>,
    /// What was sent from here and which threads just answered it, for the finished-turn chime.
    pub(crate) typed: Vec<Typed>,
    pub(crate) finished: Vec<ThreadId>,
    /// Threads stopped with prompts unsent: those wait until the person sends them.
    pub(crate) stopped: BTreeSet<ThreadId>,
    pub(crate) next: u64,
    /// The server is older than `_yi/detach`, so every thread stays attached.
    pub(crate) undetached: bool,
    /// The project folders the last poll listed on their own.
    pub(crate) folders: Vec<String>,
    /// The latest time any wire event carried.
    pub(crate) seen: Millis,
    /// The model's asks to show a thing, read off the wire and not yet answered.
    pub(crate) shows: Vec<(Value, yi_types::acp::AcpShowParams)>,
    /// What each watch pane has read of its job.
    pub watches: BTreeMap<Watched, Watch>,
    /// Commands the agent just moved to the background, for their watches to open.
    pub(crate) backgrounded: Vec<Watched>,
    /// The model's asks to hand a command to the person, read off the wire and not yet answered.
    pub(crate) handing: Vec<(Value, yi_types::acp::AcpHandoffParams)>,
    /// Each command handed to the person whose pane is open or whose end is not yet told.
    pub handoffs: Vec<Handoff>,
    /// Hand-off shells made so far: each gets the next feed instance.
    pub(crate) handed: u32,
}

/// Where the socket to the server stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Link {
    /// The client has not reported yet.
    #[default]
    Starting,
    Up {
        /// The server's version.
        server: String,
        since: Millis,
        /// How long the server took to answer as the link came up, when it was timed.
        latency: Option<Millis>,
    },
    Down {
        why: Down,
        since: Millis,
    },
}

/// The most characters of a first prompt that name its session.
const NAME_CHARS: usize = 60;

/// `words` cut at `cap` characters, with an ellipsis where it was cut.
pub fn cut(words: &str, cap: usize) -> String {
    let mut chars = words.chars();
    let kept: String = chars.by_ref().take(cap).collect();
    match chars.next() {
        Some(_) => format!("{}…", kept.trim_end()),
        None => kept,
    }
}

/// What becomes of a prompt taken back from the turn it was typed into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    Dropped,
    /// Its words are the box's again.
    Boxed,
    /// The turn stopped or ended without reading it: it is an unsent prompt again.
    Sent,
}

/// What a request asked for: how its answer is read.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// The threads of one folder, or with none the server's live ones.
    Threads(Option<String>),
    /// A new thread in `cwd`, and the options it is set to and the prompt it is sent once
    /// it exists; `improve` puts the prompt's words in its composer to be rewritten first.
    New {
        cwd: String,
        first: Vec<Value>,
        improve: bool,
        set: Vec<(String, String)>,
        things: Vec<Address>,
    },
    Resume(ThreadId),
    Prompt {
        thread: ThreadId,
        text: String,
    },
    Options(ThreadId),
    Pin(ThreadId),
    Seen(ThreadId),
    /// No view shows the thread: `_yi/detach`.
    Detach(ThreadId),
    /// Where the work stands: `_yi/recap`; `auto` when nobody typed `/recap`.
    Recap {
        thread: ThreadId,
        auto: bool,
    },
    Fork(ThreadId),
    Rewind(ThreadId),
    /// Back to before a message, then this prompt there: a sent message written again.
    Again {
        thread: ThreadId,
        text: String,
        things: Vec<Thing>,
    },
    /// Words for the running turn: `_yi/steer`.
    Steer {
        thread: ThreadId,
        text: String,
    },
    /// Those words back: `_yi/unsteer`.
    Unsteer {
        thread: ThreadId,
        text: String,
        to: Back,
    },
    Slash(ThreadId),
    /// A typed `/advise`, which takes as long as the other model does: [`Wire::advising`].
    Advise(ThreadId),
    /// The secret of this name, given to a thread; its value is not told again.
    Secret(ThreadId, String),
    /// The skills of a folder.
    Skills(String),
    /// Yi's own update: `/update`, for no thread.
    Update,
    /// A thread's usage limits, and of which provider.
    Limits(ThreadId, String),
    /// A thread's watchers: all of them, or a check or an end of one.
    Watch(ThreadId),
    /// The thread's plan ledger, for `/plantree`.
    Plan(ThreadId),
    /// A next prompt for the thread: `_yi/suggest`.
    Suggest(ThreadId),
    /// A draft rewritten before it is sent: `_yi/rewrite`.
    Rewrite {
        thread: ThreadId,
        draft: String,
    },
    /// A child agent's conversation, replayed into its thread's stream.
    Child {
        thread: ThreadId,
        child: AgentId,
    },
    Settings,
    /// A setting written; for a list or a table, with what it held before.
    Setting {
        id: String,
        was: Option<Value>,
    },
    /// The Plugins and MCP rows, listed or changed by one action.
    Manage,
    Local,
    /// A square code for a phone: `_yi/pair_code` with `square`.
    Square,
    /// A slice of a background job's output, for its watch.
    Job(Watched),
    /// How an edited file stands: `_yi/draft`.
    Draft(DraftId),
    /// A session's tests: `_yi/tests`, by the number its answer is read by.
    Tests {
        thread: ThreadId,
        ask: u64,
    },
    /// Something asked of a thread's debugger: `_yi/debug`.
    Debug {
        thread: ThreadId,
        look: bool,
    },
    Settle(DraftId),
    Bring(ThreadId, BringAsk),
    Merge(ThreadId, MergeAsk),
    /// An edited file's timeline: `_yi/history`.
    Past(DraftId),
    /// Who wrote a line of it: `_yi/why`.
    Wrote(DraftId),
    /// A question to a file's language server, by its ticket: `_yi/lsp`.
    Lang(String),
    /// A change to several files that language help on this one asked for: `_yi/edits`.
    Change(DraftId),
    /// A page of a session's search: `_yi/search`, by the number its answer is read by.
    Search {
        thread: ThreadId,
        ask: u64,
    },
    /// A session's Replace or Undo: `_yi/edits`.
    Edits(ThreadId),
    /// A thread's uncommitted work: what changed, or something done to it.
    Commit(ThreadId, CommitAsk),
    /// A hand-off's end told to its worker; a refusal ends it all the same.
    Handoff,
    /// A call whose answer carries nothing this app keeps.
    Other {
        method: String,
        thread: Option<ThreadId>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pending {
    pub(crate) asked: Asked,
    pub(crate) at: Millis,
    /// For a prompt: the stored messages that already read as it when it was sent.
    pub(crate) before: BTreeSet<EntryId>,
}

/// A prompt the server may have taken, until its branch shows a new message that reads as it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Held {
    pub(crate) thread: ThreadId,
    pub(crate) text: String,
    pub(crate) before: BTreeSet<EntryId>,
    /// Its turn is over and the server has it no more: it was read, or never came.
    pub(crate) gone: bool,
    /// The server reads it but cannot give it back: it goes with the next prompt.
    pub(crate) kept: bool,
}

/// A prompt not yet sent: its words, and what was attached as it was typed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Later {
    pub(crate) thread: ThreadId,
    pub(crate) text: String,
    pub(crate) things: Vec<Thing>,
}

/// A secret asked of the person for `thread`. Its value is in the view's field alone, never here.
#[derive(Debug, Clone, PartialEq)]
pub struct Secret {
    pub thread: ThreadId,
    pub name: yi_types::secret::SecretName,
    pub state: Given,
}

/// Where a [`Secret`] stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Given {
    Typing,
    /// In the request that has this id: the answer to an earlier one is not this one's.
    Sent(RequestId),
    /// Yi did not keep it, and why.
    Refused(String),
    /// No answer will come, so nobody here knows.
    Unsure,
}

impl Given {
    /// What there is to tell the person.
    pub fn said(&self) -> Option<String> {
        match self {
            Self::Typing => None,
            Self::Sent(_) => Some("Keeping it…".to_owned()),
            Self::Refused(why) => Some(format!("Not kept: {why}")),
            Self::Unsure => Some(
                "No answer came, so it may have been kept. If it was, giving it again is refused: it is there already.".to_owned(),
            ),
        }
    }
}

/// What a `$` may name in `cwd`, or why the server did not say.
#[derive(Debug, Clone, PartialEq)]
pub struct Skills {
    pub cwd: String,
    pub list: Result<Vec<yi_types::acp_app::AcpSkill>, String>,
    /// How many more there are than the server names in one answer.
    pub more: u64,
}

impl Skills {
    /// The server's answer, or what about it this build cannot read.
    pub fn of(cwd: String, mut result: Value) -> Self {
        let list = result
            .get_mut("skills")
            .map(Value::take)
            .unwrap_or_default();
        let list = serde_json::from_value(list).map_err(|error| error.to_string());
        let more = result.get("more").and_then(Value::as_u64);
        let more = more.unwrap_or_default();
        Self { cwd, list, more }
    }

    pub fn none(cwd: &str, why: String) -> Self {
        let (cwd, list, more) = (cwd.to_owned(), Err(why), 0);
        Self { cwd, list, more }
    }
}

/// The usage limits `thread` shows, of the provider `of`: empty for its own, `all` for every login.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub thread: ThreadId,
    pub of: String,
    pub read: Read,
}

/// The watchers `thread` shows, once Yi has said them.
#[derive(Debug, Clone, PartialEq)]
pub struct Watching {
    pub thread: ThreadId,
    pub jobs: Option<Vec<yi_types::schedule::Job>>,
    /// The watcher whose Stop was pressed once.
    pub sure: Option<String>,
    /// Why the last thing asked was refused.
    pub said: Option<String>,
}

impl Watching {
    /// The server's list, or what about it this build cannot read.
    pub fn read(result: Value) -> Result<Vec<yi_types::schedule::Job>, String> {
        serde_json::from_value::<yi_types::host_verb::HostWatchers>(result)
            .map(|read| read.watchers)
            .map_err(|error| error.to_string())
    }
}

/// Yi putting its newest release in its own place, as its machine tells it: its lines so far,
/// with its answer or why there is none after them once it is over.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Updating {
    pub said: Vec<String>,
    pub over: bool,
}

/// Where a [`Limits`] stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Asked,
    Said(Vec<yi_types::acp_app::AcpQuota>),
    Refused(String),
}

impl Read {
    /// The server's answer, or what about it this build cannot read.
    pub fn of(result: Value) -> Self {
        match serde_json::from_value::<yi_types::acp_app::AcpQuotaResult>(result) {
            Ok(read) => Self::Said(read.sections),
            Err(error) => Self::Refused(error.to_string()),
        }
    }
}

/// A request that got no result, for whoever asked to show.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub id: RequestId,
    pub at: Millis,
    pub asked: Asked,
    pub why: Refusal,
}

impl Asked {
    /// An ask with no deadline: it waits on a turn, on the keychain's person, on a server's prompt, or
    /// on a folder written, a program, a hook or a push, and only its answer says what was done.
    pub(crate) fn unhurried(&self) -> bool {
        match self {
            Self::Prompt { .. }
            | Self::Slash(_)
            | Self::Advise(_)
            | Self::Update
            | Self::Secret(..)
            | Self::Debug { .. }
            | Self::Tests { .. }
            | Self::Edits(_)
            | Self::Change(_)
            | Self::Merge(_, MergeAsk::Go)
            | Self::Bring(_, BringAsk::Finish) => true,
            Self::Commit(_, ask) => *ask != CommitAsk::Changes,
            _ => false,
        }
    }

    /// What a call of `method` with `params` asks for.
    pub(crate) fn of(method: &str, params: &Value) -> Self {
        let text = |at: &str| params.pointer(at).and_then(Value::as_str);
        let thread = text("/sessionId").map(ThreadId::new);
        if let (Some(ask), Some(thread)) = (CommitAsk::of(method, params), &thread) {
            return Self::Commit(thread.clone(), ask);
        }
        let file = |thread| DraftId {
            thread,
            path: text("/path").unwrap_or_default().to_owned(),
        };
        match (method, thread) {
            (request::LIST, _) => Self::Threads(text("/cwd").map(str::to_owned)),
            (request::SETTINGS, _) => Self::Settings,
            (request::SET_DEFAULT, _) => Self::Setting {
                id: text("/id").unwrap_or_default().to_owned(),
                was: params.get("was").cloned(),
            },
            (request::EXT_LIST | request::EXT_ACT | request::LOGIN, _) => Self::Manage,
            (request::LOCAL, _) => Self::Local,
            (request::PAIR_CODE, _) => Self::Square,
            (yi_types::acp::HANDOFF_DONE_METHOD, _) => Self::Handoff,
            (yi_types::acp::JOB_OUTPUT_METHOD, Some(thread)) => {
                let job = params.get("job").and_then(Value::as_u64);
                Self::Job((thread, job.unwrap_or_default()))
            }
            (yi_types::testing::TESTS_METHOD, Some(thread)) => Self::Tests { thread, ask: 0 },
            (yi_types::draft::DRAFT_METHOD, Some(thread)) => Self::Draft(file(thread)),
            (yi_types::settle::SETTLE_METHOD, Some(thread)) => Self::Settle(file(thread)),
            (yi_types::settle::BRING_METHOD, Some(thread)) => {
                let ask = BringAsk::deserialize(params).unwrap_or(BringAsk::Look);
                Self::Bring(thread, ask)
            }
            (request::MERGE, Some(thread)) => Self::Merge(thread, MergeAsk::of(params)),
            (yi_types::history::HISTORY_METHOD, Some(thread)) => Self::Past(file(thread)),
            (WHY, Some(thread)) => Self::Wrote(file(thread)),
            (yi_types::acp_method::LSP_METHOD, _) => {
                Self::Lang(text("/ticket").unwrap_or_default().to_owned())
            }
            (yi_types::search::SEARCH_METHOD, Some(thread)) => Self::Search { thread, ask: 0 },
            (yi_types::edits::EDITS_METHOD, Some(thread)) => Self::Edits(thread),
            (yi_types::debug::DEBUG_METHOD, Some(thread)) => Self::Debug {
                thread,
                look: text("/do") == Some("look"),
            },
            (request::NEW, _) => Self::New {
                cwd: text("/cwd").unwrap_or_default().to_owned(),
                first: Vec::new(),
                improve: false,
                set: Vec::new(),
                things: Vec::new(),
            },
            (request::PROMPT, Some(thread)) => Self::Prompt {
                thread,
                text: text("/prompt/0/text").unwrap_or_default().to_owned(),
            },
            (request::STEER, Some(thread)) => Self::Steer {
                thread,
                text: text("/text").unwrap_or_default().to_owned(),
            },
            (request::UNSTEER, Some(thread)) => Self::Unsteer {
                thread,
                text: text("/text").unwrap_or_default().to_owned(),
                to: Back::Dropped,
            },
            (request::RESUME, Some(thread)) => Self::Resume(thread),
            (request::SET_OPTION, Some(thread)) => Self::Options(thread),
            (request::PIN, Some(thread)) => Self::Pin(thread),
            (request::SEEN, Some(thread)) => Self::Seen(thread),
            (request::DETACH, Some(thread)) => Self::Detach(thread),
            (request::RECAP, Some(thread)) => Self::Recap {
                thread,
                auto: params.get("auto") == Some(&Value::Bool(true)),
            },
            (request::FORK, Some(thread)) => Self::Fork(thread),
            (request::REWIND, Some(thread)) => Self::Rewind(thread),
            (request::SLASH, Some(thread)) if thread.as_str().is_empty() => Self::Update,
            (request::SLASH, Some(thread))
                if text("/line")
                    .is_some_and(|line| line.split_whitespace().next() == Some("advise")) =>
            {
                Self::Advise(thread)
            }
            (request::SLASH, Some(thread)) => Self::Slash(thread),
            (request::SECRET, Some(thread)) => {
                Self::Secret(thread, text("/name").unwrap_or_default().to_owned())
            }
            (request::SKILLS, _) => Self::Skills(text("/cwd").unwrap_or_default().to_owned()),
            (request::QUOTA, Some(thread)) => {
                Self::Limits(thread, text("/provider").unwrap_or_default().to_owned())
            }
            (request::HOST, Some(thread)) => Self::Watch(thread),
            (request::PLAN, Some(thread)) => Self::Plan(thread),
            (request::SUGGEST, Some(thread)) => Self::Suggest(thread),
            (request::REWRITE, Some(thread)) => Self::rewrite(thread, params),
            (request::CHILD_REPLAY, Some(thread)) => Self::Child {
                thread,
                child: AgentId::new(text("/childId").unwrap_or_default()),
            },
            (method, thread) => Self::Other {
                method: method.to_owned(),
                thread,
            },
        }
    }
}

impl Wire {
    /// A far host that has not answered: the view is read only and nothing is asked of it,
    /// since an answer typed now could reach a question settled meanwhile.
    pub fn offline(&self) -> bool {
        self.far.is_some() && !matches!(self.link, Link::Up { .. })
    }

    /// The value each option of the next new thread gets: New chat's pick, else the server's.
    pub fn fresh(&self) -> Vec<(String, String)> {
        let picked = |id: &String| self.starting.iter().any(|(option, _)| option == id);
        let unpicked = self.defaults.iter().filter(|(id, _)| !picked(id));
        self.starting.iter().chain(unpicked).cloned().collect()
    }

    /// What New chat's improve control shows: none while no thread's server has a rewriter
    /// model, `Some(None)` when off.
    pub fn improving(&self) -> Option<Option<RewriteLength>> {
        let known = self.threads.values().find_map(|thread| thread.rewriter)?;
        Some(self.improve.unwrap_or(Some(known)))
    }

    /// The wire's own clock: never earlier than the latest time an event carried.
    pub(crate) fn clock(&mut self, at: Millis) -> Millis {
        self.seen = self.seen.max(at);
        self.seen
    }

    /// What a request changes before its answer comes.
    fn presume(&mut self, asked: &Asked) {
        match asked {
            Asked::Resume(thread) => {
                if let Some(thread) = self.threads.get_mut(thread) {
                    thread.sync = Sync::Resuming;
                }
            }
            Asked::Seen(thread) => {
                if let Some(thread) = self.threads.get_mut(thread) {
                    (thread.unseen_listed, thread.unseen_here) = (0, 0);
                }
            }
            Asked::Plan(thread) => {
                if let Some(thread) = self.threads.get_mut(thread) {
                    thread.ledger = Some(Ledger::Asked);
                }
            }
            // A square asked for again hides the last one, which may be spent.
            Asked::Square => (self.square, self.square_asked) = (None, None),
            Asked::Settings | Asked::Setting { .. } | Asked::Manage => {
                self.settings_refused = None;
            }
            Asked::Update => self.update = Some(Updating::default()),
            Asked::Unsteer { thread, text, .. } => self.untyped(thread, text),
            Asked::Threads(_)
            | Asked::Detach(_)
            | Asked::Prompt { .. }
            | Asked::Steer { .. }
            | Asked::Local
            | Asked::Job(_)
            | Asked::Draft(_)
            | Asked::Debug { .. }
            | Asked::Settle(_)
            | Asked::Bring(..)
            | Asked::Merge(..)
            | Asked::Past(_)
            | Asked::Wrote(_)
            | Asked::Lang(_)
            | Asked::Change(_)
            | Asked::Search { .. }
            | Asked::Edits(_)
            | Asked::Tests { .. }
            | Asked::Commit(..)
            | Asked::Handoff
            | Asked::New { .. }
            | Asked::Options(_)
            | Asked::Pin(_)
            | Asked::Recap { .. }
            | Asked::Fork(_)
            | Asked::Rewind(_)
            | Asked::Again { .. }
            | Asked::Slash(_)
            | Asked::Advise(_)
            | Asked::Secret(..)
            | Asked::Skills(..)
            | Asked::Limits(..)
            | Asked::Watch(_)
            | Asked::Suggest(_)
            | Asked::Rewrite { .. }
            | Asked::Child { .. }
            | Asked::Other { .. } => {}
        }
    }

    /// One more line of the update; the last once it is `over`.
    pub(crate) fn updating(&mut self, line: String, over: bool) {
        if let Some(update) = &mut self.update {
            update.said.push(line);
            update.over = over;
        }
    }

    /// Whether a settings read or write is still unanswered, so the rows may be behind.
    pub fn setting(&self) -> bool {
        let read = |pending: &Pending| matches!(pending.asked, Asked::Settings);
        self.saving() || self.pending.values().any(read)
    }

    /// Whether a write of a setting is still unanswered; its answer holds every row.
    pub(crate) fn saving(&self) -> bool {
        let write = |pending: &Pending| matches!(pending.asked, Asked::Setting { .. });
        self.pending.values().any(write)
    }

    /// Puts `value` in the list or the table `id` ahead of Yi's answer and gives what it held:
    /// the next change, made before that answer, is made from this one.
    pub(crate) fn exchange(&mut self, id: &str, value: Value) -> Option<Value> {
        let mut rows = self.settings.iter_mut().filter_map(|kept| match kept {
            Kept::Known(row) => Some(row),
            Kept::Raw(_) => None,
        });
        let row = rows.find(|row| row.id == id)?;
        // An older Yi sends how many a list holds, which is no value to change.
        let whole = matches!(row.kind, SettingKind::List | SettingKind::Json);
        (whole && !row.value.is_number()).then(|| std::mem::replace(&mut row.value, value))
    }

    /// Whether any thread list is still unanswered.
    pub(crate) fn listing(&self) -> bool {
        let list = |pending: &Pending| matches!(pending.asked, Asked::Threads(_));
        self.pending.values().any(list)
    }

    /// Makes a call to the server and remembers what it asked, to read the answer by.
    pub(crate) fn call(
        &mut self,
        method: &str,
        params: Value,
        at: Millis,
        out: &mut Vec<Request>,
    ) -> RequestId {
        let asked = Asked::of(method, &params);
        self.presume(&asked);
        self.typed(&asked, &params);
        let before = self.prompted(&asked);
        let request = Request::call(self.next, method, params);
        let id = RequestId::number(self.next);
        self.next = self.next.saturating_add(1);
        self.pending
            .insert(id.clone(), Pending { asked, at, before });
        out.push(request);
        id
    }

    /// Takes a frame a recording's client sent as this app's own: a call is remembered so
    /// its recorded answer is read, and an answer to an ask marks the ask.
    pub(crate) fn sent(&mut self, frame: &Value, at: Millis) {
        let params = frame.get("params").unwrap_or(&Value::Null);
        match (frame.get("method").and_then(Value::as_str), frame.get("id")) {
            (Some(method), Some(id)) => {
                let asked = Asked::of(method, params);
                self.presume(&asked);
                self.typed(&asked, params);
                let before = self.prompted(&asked);
                if let Some(number) = id.as_u64() {
                    self.next = self.next.max(number.saturating_add(1));
                }
                let pending = Pending { asked, at, before };
                self.pending.insert(RequestId::of(id), pending);
            }
            (None, Some(id)) => {
                let option = frame.pointer("/result/outcome/optionId");
                self.chose(id, option.and_then(Value::as_str));
            }
            (Some(_) | None, None) => {}
        }
    }

    /// The id the next request will carry. A view reads it before it runs a command, then
    /// finds the thread that command made, or why it failed, by it.
    pub fn ticket(&self) -> RequestId {
        RequestId::number(self.next)
    }

    /// The thread the request `ticket` made.
    pub fn born(&self, ticket: &RequestId) -> Option<&Thread> {
        self.threads
            .values()
            .find(|thread| thread.born.as_ref() == Some(ticket))
    }

    /// Why the request `ticket` got no result, if it failed.
    pub fn failed(&self, ticket: &RequestId) -> Option<&Failure> {
        self.failures.iter().rev().find(|fail| &fail.id == ticket)
    }

    /// Whether the request `ticket` is still to be answered.
    pub fn waits(&self, ticket: &RequestId) -> bool {
        self.pending.contains_key(ticket)
    }

    /// Prompts sent to `thread` that the server has not taken yet, oldest first.
    pub fn queued(&self, thread: &ThreadId) -> impl Iterator<Item = &str> + use<'_> {
        self.steers(thread).chain(self.prompts(thread, true))
    }

    /// [`Wire::queued`] less [`Wire::sending`]: the prompts that wait their turn.
    pub fn behind(&self, thread: &ThreadId) -> impl Iterator<Item = &str> + use<'_> {
        let prompts = self.prompts(thread, self.runs(thread));
        self.steers(thread).chain(prompts)
    }

    /// Prompts on their way to `thread` while it runs nothing: the person's words, before the
    /// turn they start shows them.
    pub fn sending(&self, thread: &ThreadId) -> impl Iterator<Item = &str> + use<'_> {
        let idle = !self.runs(thread);
        self.prompting(thread).filter(move |_| idle)
    }

    /// How many of [`Wire::queued`], its first ones, the server has to read, none once a Stop
    /// holds them, and whether the running turn reads them; else the next prompt's does.
    pub fn joining(&self, thread: &ThreadId) -> (usize, bool) {
        if self.holds(thread) {
            return (0, true);
        }
        let mut steered = self.steered.iter().filter(|held| &held.thread == thread);
        let next = !self.runs(thread) && steered.any(|held| held.kept);
        (self.steers(thread).count(), !next)
    }

    /// The server has words of `thread` that it can still give back.
    fn lent(&self, thread: &ThreadId) -> bool {
        let mut steered = self.steered.iter();
        steered.any(|held| &held.thread == thread && !held.kept)
    }

    /// The words the running turn was sent and has not shown yet.
    fn steers(&self, thread: &ThreadId) -> impl Iterator<Item = &str> + use<'_> {
        let to = thread.clone();
        let steered = self.steered.iter().filter(move |held| held.thread == to);
        steered.map(|held| held.text.as_str())
    }

    /// The prompts of `thread` that can still be taken back, oldest first, each with what goes
    /// with it.
    pub fn recallable(&self, thread: &ThreadId) -> Vec<(&str, &[Thing])> {
        let asked = |words: &str| {
            self.pending.values().any(|pending| {
                matches!(&pending.asked, Asked::Unsteer { thread: of, text, .. }
                    if of == thread && text == words)
            })
        };
        let none: &[Thing] = &[];
        let steers = self.steers(thread).filter(|words| !asked(words));
        let later = self.later.iter().filter(|later| &later.thread == thread);
        let later = later.map(|later| (later.text.as_str(), later.things.as_slice()));
        steers.map(|words| (words, none)).chain(later).collect()
    }

    /// Whether words sent to `thread` now join the turn it runs.
    pub fn joins(&self, thread: &ThreadId) -> bool {
        self.runs(thread) && !self.threads.get(thread).is_some_and(Thread::lost)
    }

    fn prompting(&self, thread: &ThreadId) -> impl Iterator<Item = &str> + use<'_> {
        let thread = thread.clone();
        self.pending
            .values()
            .filter_map(move |pending| match &pending.asked {
                Asked::Prompt { thread: to, text } if *to == thread => Some(text.as_str()),
                _ => None,
            })
    }

    fn prompts(&self, thread: &ThreadId, sent: bool) -> impl Iterator<Item = &str> + use<'_> {
        let (to, unsent) = (thread.clone(), thread.clone());
        let held = self.held.iter().filter(move |held| held.thread == to);
        let pending = self.prompting(thread).filter(move |_| sent);
        let later = self
            .later
            .iter()
            .filter(move |later| later.thread == unsent);
        held.map(|held| held.text.as_str())
            .chain(pending)
            .chain(later.map(|later| later.text.as_str()))
    }

    /// What a session is called: its title, else the first words it was sent, else New chat.
    /// The server names a session only after its first turn, and its id names nothing.
    pub fn name(&self, thread: &Thread) -> String {
        let messages = thread.transcript.messages.iter();
        let said = messages
            .filter_map(|message| message.said())
            .find(|said| said.user);
        let typed = said.and_then(|said| {
            said.blocks.into_iter().find_map(|block| match block {
                Block::Text(words) => Some(words),
                Block::Thinking(_) | Block::Call(_) => None,
            })
        });
        let first = typed.or_else(|| self.queued(&thread.id).next().map(str::to_owned));
        let words = first
            .as_deref()
            .and_then(|words| words.lines().find(|l| !l.trim().is_empty()));
        match (&thread.title, words) {
            (Some(title), _) => title.clone(),
            (None, Some(words)) => cut(words.trim(), NAME_CHARS),
            (None, None) => "New chat".to_owned(),
        }
    }

    /// A thread that runs, or has a prompt not yet taken or not yet sent, takes no prompt now.
    /// Incident: Yi held a prompt sent mid-turn as a follow-up, lost it to a Stop, never answered.
    pub fn busy(&self, thread: &ThreadId) -> bool {
        self.runs(thread) || self.prompts(thread, true).next().is_some()
    }

    pub(crate) fn runs(&self, thread: &ThreadId) -> bool {
        let busy = |t: &Thread| matches!(t.state, Run::Running | Run::NeedsYou | Run::Other(_));
        self.threads.get(thread).is_some_and(busy)
    }

    /// Whether a typed `/advise` of the thread has no answer yet: a Stop ends it, turn or no turn.
    pub fn advising(&self, thread: &ThreadId) -> bool {
        (self.pending.values()).any(|out| matches!(&out.asked, Asked::Advise(of) if of == thread))
    }

    /// The thread's unsent prompts wait for the person to send them, since it was stopped.
    pub fn holds(&self, thread: &ThreadId) -> bool {
        self.stopped.contains(thread) && self.waits_unsent(thread)
    }

    /// Whether `thread` has words that no turn has read and that this app can still send.
    pub(crate) fn waits_unsent(&self, thread: &ThreadId) -> bool {
        self.lent(thread) || self.later.iter().any(|later| &later.thread == thread)
    }

    /// Takes back what a turn ended without reading: Yi keeps such words unread until the next
    /// prompt. Newest first, since each goes before the ones already back.
    fn reclaim(&mut self, at: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let asked = self
            .pending
            .values()
            .filter_map(|pending| match &pending.asked {
                Asked::Steer { thread, .. } | Asked::Unsteer { thread, .. } => Some(thread.clone()),
                _ => None,
            });
        // Every answer is awaited first, else a later message goes back before an earlier one.
        let asked: Vec<ThreadId> = asked.collect();
        let mut over = self.steered.clone();
        over.retain(|Held { thread, kept, .. }| {
            let synced = self.threads.get(thread).map(|thread| thread.sync);
            let known = synced.is_none_or(Sync::live);
            known && !kept && !self.runs(thread) && !asked.contains(thread)
        });
        for Held { thread, text, .. } in over.iter().filter(|held| held.gone) {
            self.unsteered(thread, text);
            if let Some(thread) = self.threads.get_mut(thread) {
                put_back(&mut thread.prefill, text);
            }
        }
        for Held { thread, text, .. } in over.iter().rev().filter(|held| !held.gone) {
            self.unsteer(thread, text, Back::Sent, at, out);
        }
    }

    /// Sends the oldest unsent prompt of each thread that runs nothing, owes no answer and
    /// was not stopped with them waiting.
    pub(crate) fn release(&mut self, at: Millis, out: &mut Vec<Request>) {
        self.reclaim(at, out);
        let mut stopped = std::mem::take(&mut self.stopped);
        stopped.retain(|thread| self.waits_unsent(thread));
        self.stopped = stopped;
        let mut threads: Vec<ThreadId> = self.later.iter().map(|l| l.thread.clone()).collect();
        threads.retain(|thread| !self.stopped.contains(thread) && !self.lent(thread));
        threads.dedup();
        for thread in threads {
            let unsent = self.later.iter().filter(|l| l.thread == thread).count();
            let sent = self.prompts(&thread, true).count().saturating_sub(unsent);
            let first = self.later.iter().position(|l| l.thread == thread);
            if let (false, 0, Some(first)) = (self.runs(&thread), sent, first) {
                let later = self.later.remove(first);
                let blocks = blocks(&later.text, &later.things);
                let params = request::prompt(&later.thread, &blocks);
                self.call(request::PROMPT, params, at, out);
            }
        }
    }

    /// The stored messages of a prompt's thread that read as it.
    fn prompted(&self, asked: &Asked) -> BTreeSet<EntryId> {
        let (Asked::Prompt { thread, text } | Asked::Steer { thread, text }) = asked else {
            return BTreeSet::new();
        };
        let thread = self.threads.get(thread);
        let said = thread.map(|thread| thread.transcript.prompted(text).cloned().collect());
        said.unwrap_or_default()
    }

    /// Lets go of the lost prompts that the branch of `id` now shows the server took.
    pub(crate) fn taken(&mut self, id: &ThreadId) {
        let Some(thread) = self.threads.get(id) else {
            return;
        };
        let mut claimed = BTreeSet::new();
        let mut lost = |held: &Held| {
            let fresh =
                |entry: &&EntryId| !held.before.contains(*entry) && !claimed.contains(*entry);
            let took = (&held.thread == id)
                .then(|| thread.transcript.prompted(&held.text).find(fresh))
                .flatten();
            took.map(|entry| claimed.insert(entry.clone())).is_none()
        };
        self.held.retain(&mut lost);
        self.steered.retain(&mut lost);
        // Invariant: one stored message answers for one lost prompt, however many read alike.
        let waiting = self.held.iter_mut().chain(&mut self.steered);
        for held in waiting.filter(|held| &held.thread == id) {
            held.before.extend(claimed.iter().cloned());
        }
    }

    /// Lets go of the first prompt of `thread` typed into its turn that reads as `words`; false
    /// when none does.
    pub(crate) fn unsteered(&mut self, thread: &ThreadId, words: &str) -> bool {
        let read = |held: &Held| &held.thread == thread && held.text == words;
        let at = self.steered.iter().position(read);
        at.map(|at| self.steered.remove(at)).is_some()
    }

    /// Lets go of the last unsent prompt of `thread` that reads as `words`.
    pub(crate) fn unsent(&mut self, thread: &ThreadId, words: &str) -> Option<Later> {
        let read = |later: &Later| &later.thread == thread && later.text == words;
        let at = self.later.iter().rposition(read)?;
        Some(self.later.remove(at))
    }
}
