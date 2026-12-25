use yi_types::settle::BringAsk;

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
    Draft(DraftKind),
}

/// An ask about an unsaved text; an editor goes by its draft's id, as its tab may move meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftKind {
    Text(u64),
    Clashes(u64),
    Bring(SessionId, BringAsk),
}
