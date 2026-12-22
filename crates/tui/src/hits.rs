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
    /// Each child row of the live roster: where it stands and the subagent it opens.
    pub children: Vec<(Rect, String)>,
    pub close: Option<Rect>,
}

/// Where the live roster's child rows land on screen, given the painted layout.
pub fn roster_rects(
    roster: &[(usize, String)],
    (live, shown, below): (usize, usize, usize),
    area: Rect,
) -> Vec<(Rect, String)> {
    let offset = i64::try_from(shown.saturating_add(below))
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(live).unwrap_or(i64::MAX));
    roster
        .iter()
        .filter_map(|(at, id)| {
            let row = offset.saturating_add(i64::try_from(*at).ok()?);
            let row = u16::try_from(usize::try_from(row).ok()?).ok()?;
            let rect = Rect::new(area.left(), area.top().saturating_add(row), area.width, 1);
            (row < area.height).then_some((rect, id.clone()))
        })
        .collect()
}

pub fn roster_close_rect(
    close: Option<(usize, std::ops::Range<usize>)>,
    (live, shown, below): (usize, usize, usize),
    area: Rect,
) -> Option<Rect> {
    let (at, range) = close?;
    let offset = i64::try_from(shown.saturating_add(below))
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(live).unwrap_or(i64::MAX));
    let row = offset.saturating_add(i64::try_from(at).ok()?);
    let row = u16::try_from(usize::try_from(row).ok()?).ok()?;
    if row >= area.height {
        return None;
    }
    let col = u16::try_from(range.start).ok()?;
    if col >= area.width {
        return None;
    }
    let width = u16::try_from(range.end.saturating_sub(range.start))
        .unwrap_or(1)
        .max(1)
        .min(area.width.saturating_sub(col));
    Some(Rect::new(
        area.left().saturating_add(col),
        area.top().saturating_add(row),
        width,
        1,
    ))
}
