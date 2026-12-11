use ratatui::layout::Rect;
use yi_types::config::RewriteLength;

pub const SESSION_ACTION_PREFIX: &str = "↗ Open session";
pub const OFFER_HERE_PREFIX: &str = "✓ Do";
pub const OFFER_NEW_PREFIX: &str = "↗ Start";

/// One full session a tool card offers to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAction {
    pub id: String,
    pub title: String,
    pub cwd: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferTarget {
    Here,
    NewParent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferAction {
    pub title: String,
    pub prompt: String,
    pub target: OfferTarget,
}

pub fn offer_choice_text(action: &OfferAction) -> String {
    match action.target {
        OfferTarget::Here => format!(
            "The user selected this model-proposed task to do here.\nModel-proposed title: {}\nModel-proposed prompt:\n{}\nCarry out this proposal in this session.",
            action.title, action.prompt
        ),
        OfferTarget::NewParent => format!(
            "The user selected this model-proposed task for a new parent.\nModel-proposed title: {}\nModel-proposed prompt:\n{}\nCall session_new with this title and prompt, then stop.",
            action.title, action.prompt
        ),
    }
}

/// What a pane's last paint drew that a press or a hover can land on.
#[derive(Default)]
pub struct ChatHits {
    /// Each run chip: where it stands, its cell and its ordinal among that cell's shell blocks.
    pub runs: Vec<(Rect, usize, usize)>,
    pub improve: Vec<(Rect, Option<RewriteLength>)>,
    /// Each session action row: where it stands and the session it opens.
    pub sessions: Vec<(Rect, SessionAction)>,
    /// Each offer action row: where it stands and the choice it sends.
    pub offers: Vec<(Rect, OfferAction)>,
}
