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
    Recap(SessionId, Option<u64>),
    Watch(PaneId),
    Handoff,
    /// `_yi/folders` for the folder the palette's query names, as typed.
    Folders(String),
    /// `_yi/read` of the worker's log, for a lists pane.
    Log(PaneId),
    /// The editor, by its draft's id: its tab may have moved since the ask.
    Draft(u64),
}
