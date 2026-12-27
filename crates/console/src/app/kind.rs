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
    /// The editor, by its draft's id: its tab may have moved since the ask.
    Draft(u64),
    /// The editor whose timeline it is, by its draft's id.
    History(u64),
    /// The editor, and the line on its screen.
    WhoWrote(u64, usize),
    /// A search pane by its id, and the number its answer is read by.
    Search(u64, u64),
    Edits(u64),
    /// The file of a search pane's picked line.
    SearchFile(u64, String),
}
