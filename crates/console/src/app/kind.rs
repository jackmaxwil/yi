use yi_types::settle::BringAsk;

use crate::layout::PaneId;
use crate::model::SessionId;

pub use super::settings::Ask;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestKind {
    Initialize,
    ListWorker,
    ListDaemon,
    NewSession(PaneId, String),
    Pin(SessionId),
    Resume(SessionId),
    Detach(SessionId),
    Prompt(super::prompt::Resend),
    Cancel,
    Seen,
    Tracked(SessionId, Vec<String>, bool),
    BranchDiff(SessionId),
    Why(SessionId),
    Commit(SessionId, crate::commit::Ask),
    Slash(SessionId),
    Secret(SessionId),
    Rewind(SessionId),
    Plan(SessionId),
    SetConfig(SessionId),
    Settings(PaneId, Ask),
    Manage(PaneId),
    Sidebar(Ask),
    Fork(PaneId),
    Open(String),
    Steer(Option<(SessionId, String)>),
    Shutdown,
    Rewrite(SessionId, u64),
    SetRewriteLength(SessionId),
    Suggest(SessionId, u64),
    Recap(SessionId, Option<u64>),
    Watch(PaneId),
    Handoff,
    /// Whether it asks how the debugger stands, or something of it.
    Debug(SessionId, bool),
    /// `_yi/folders` for the folder the palette's query names, as typed.
    Folders(String),
    /// `_yi/read` of the worker's log, for a lists pane.
    Log(PaneId),
    Draft(DraftKind),
    /// The editor whose timeline it is, by its draft's id.
    History(u64),
    /// The editor, and the line on its screen.
    WhoWrote(u64, usize),
    /// Language help for an editor by its draft's id, and the question's ticket.
    Code(u64, String),
    /// A change to several files that the file with this draft asked for.
    CodeChange(u64),
    /// A search pane by its id, and the number its answer is read by.
    Search(u64, u64),
    Edits(u64),
    /// The file of a search pane's picked line.
    SearchFile(u64, String),
    /// A session's tests, and the number its answer is read by.
    Tests(SessionId, u64),
}

/// An ask about an unsaved text; an editor goes by its draft's id, as its tab may move meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftKind {
    Text(u64),
    Clashes(u64),
    Bring(SessionId, BringAsk),
}
