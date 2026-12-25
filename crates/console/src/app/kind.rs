use crate::layout::PaneId;
use crate::model::SessionId;

use super::settings::Ask;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestKind {
    Initialize,
    ListWorker,
    ListDaemon,
    NewSession(PaneId, String),
    Pin(SessionId),
    Resume(SessionId),
    Prompt(super::chat::Resend),
    Cancel,
    Seen,
    Tracked(SessionId, Vec<String>, bool),
    BranchDiff(SessionId),
    Why(SessionId),
    Slash(SessionId),
    Secret(SessionId),
    Rewind(SessionId),
    Plan(SessionId),
    SetConfig(SessionId),
    Settings(PaneId, Ask),
    Manage(PaneId),
    Sidebar,
    Fork(PaneId),
    Open(String),
    Steer(Option<(SessionId, String)>),
    Shutdown,
    Rewrite(SessionId, u64),
    SetRewriteLength(SessionId),
    Suggest(SessionId, u64),
    Recap(SessionId),
    Watch(PaneId),
    Handoff,
    /// The editor, by its draft's id: its tab may have moved since the ask.
    Draft(u64),
    /// Language help for that editor, by the question's ticket.
    Code(u64, String),
    /// A change to several files that the file with this draft asked for.
    CodeChange(u64),
    /// A search pane by its id, and the number its answer is read by.
    Search(u64, u64),
    Edits(u64),
    /// The file of a search pane's picked line.
    SearchFile(u64, String),
}
