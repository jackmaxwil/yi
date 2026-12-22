use ratatui::layout::Rect;
use yi_types::message::Content;

use super::App;
use crate::render::Chip;

/// What the last pane paint drew: its top row and left column, and for each row its transcript
/// cell (`None` on the live turn) and run chip.
#[derive(Default)]
pub(crate) struct PaneRows {
    pub(crate) top: u16,
    pub(crate) left: u16,
    pub(crate) rows: Vec<Option<(usize, Chip)>>,
    /// Rows above the composer when no transcript row was drawn, the room a start screen has.
    pub(crate) blank: Option<u16>,
    /// Per transcript row, the session action ordinal on that row, if it is an action row.
    pub(crate) sessions: Vec<Option<(usize, usize)>>,
    pub(crate) offers: Vec<Option<(usize, usize)>>,
    /// Each child row of the roster on the last paint, with the subagent it opens.
    pub(crate) children: Vec<(Rect, String)>,
    /// The header close control drawn on the last paint, when there is one.
    pub(crate) close: Option<Rect>,
}
impl App {
    pub fn child_spot(&self, id: &str) -> (String, usize, usize) {
        let name = self
            .tasks
            .get(id)
            .map(|state| state.cell.description.clone())
            .unwrap_or_default();
        let of = self
            .task_order
            .iter()
            .position(|each| each.as_str() == id)
            .map_or(1, |at| at.saturating_add(1));
        (name, of, self.task_order.len())
    }

    /// Invariant: the rule line names the child, so a transcript opened beside the parent still
    /// says whose branch it shows; the entries arrive afterwards as [`crate::port::Reply::ChildHistory`].
    pub fn bind_child(&mut self, id: &str, name: &str, of: usize, total: usize) {
        self.focused = Some(id.to_owned());
        self.commit_cell(&crate::cell::Cell::Rule {
            text: crate::focus::child_rule(name, of, total),
            accent_name: id.to_owned(),
        });
        self.scheduler.request();
    }

    /// What a pinned view's rows were measured at: the width, and the card budget heights read.
    pub(crate) fn pane_key(&self) -> (usize, usize) {
        (
            self.content_width(),
            crate::budget::card_rows(self.rows, false),
        )
    }

    /// Each position of the composer's idle improve control on the last paint, as a rectangle.
    pub fn rewrite_slots(&self) -> Vec<(Rect, Option<yi_types::config::RewriteLength>)> {
        let Some((left, row)) = self.composer.foot_at() else {
            return Vec::new();
        };
        let found = self.composer.rewrite.slots(self.width);
        found
            .into_iter()
            .map(|(at, wide, position)| {
                (Rect::new(left.saturating_add(at), row, wide, 1), position)
            })
            .collect()
    }

    /// Everything on the last paint a press or a hover can land on: run chips, the improve
    /// control's positions and the roster's child rows.
    pub fn chat_hits(&self) -> crate::hits::ChatHits {
        crate::hits::ChatHits {
            runs: self.run_chips(),
            improve: self.rewrite_slots(),
            sessions: self.action_chips(
                &self.pane_rows.sessions,
                crate::cell::ToolCell::session_actions,
            ),
            offers: self.action_chips(&self.pane_rows.offers, crate::cell::ToolCell::offer_actions),
            children: self.pane_rows.children.clone(),
            close: self.pane_rows.close,
        }
    }

    /// The roster row under the pointer: the next paint tints its name, so the row answers.
    pub fn set_hover_child(&mut self, child: Option<String>) {
        if self.hover_child == child {
            return;
        }
        if let Some(previous) = self.hover_child.take() {
            self.resume_deadline(&previous, self.clock.now());
        }
        self.hover_child = child;
    }

    pub fn dismiss_finished(&mut self) {
        let now = self.clock.now();
        self.close_finished(now);
    }

    pub fn set_hover_close(&mut self, on: bool) {
        if self.hover_close != on {
            self.hover_close = on;
            self.scheduler.request();
        }
    }

    pub fn hover_child(&self) -> Option<&str> {
        self.hover_child.as_deref()
    }
    pub fn hover_close(&self) -> bool {
        self.hover_close
    }

    pub fn is_child_pinned(&self, id: &str) -> bool {
        self.pinned_children.contains(id)
    }

    fn action_chips<T: Clone>(
        &self,
        actions: &[Option<(usize, usize)>],
        get: impl Fn(&crate::cell::ToolCell) -> Vec<T>,
    ) -> Vec<(Rect, T)> {
        let rows = &self.pane_rows;
        actions
            .iter()
            .enumerate()
            .filter_map(|(at, action)| {
                let (cell, ordinal) = action.as_ref()?;
                let action = get(self.history.tool_cell(*cell)?).get(*ordinal)?.clone();
                let y = rows.top.saturating_add(u16::try_from(at).ok()?);
                let width = u16::try_from(self.content_width()).unwrap_or(u16::MAX);
                Some((Rect::new(rows.left, y, width, 1), action))
            })
            .collect()
    }

    fn action_at<T>(chips: Vec<(Rect, T)>, x: u16, y: u16) -> Option<T> {
        chips
            .into_iter()
            .find(|(rect, _)| x >= rect.x && x < rect.x.saturating_add(rect.width) && y == rect.y)
            .map(|(_, action)| action)
    }

    pub fn has_session_actions(&self) -> bool {
        self.pane_rows.sessions.iter().any(Option::is_some)
    }

    pub(crate) fn session_action_at(&self, x: u16, y: u16) -> Option<crate::hits::SessionAction> {
        Self::action_at(
            self.action_chips(
                &self.pane_rows.sessions,
                crate::cell::ToolCell::session_actions,
            ),
            x,
            y,
        )
    }

    pub fn has_offer_actions(&self) -> bool {
        self.pane_rows.offers.iter().any(Option::is_some)
    }

    pub fn has_actions(&self) -> bool {
        self.has_session_actions() || self.has_offer_actions()
    }

    pub(crate) fn offer_action_at(&self, x: u16, y: u16) -> Option<crate::hits::OfferAction> {
        Self::action_at(
            self.action_chips(&self.pane_rows.offers, crate::cell::ToolCell::offer_actions),
            x,
            y,
        )
    }

    pub fn bottom_area(&self) -> Option<Rect> {
        self.bottom_rect
    }

    pub fn pick_rewrite(&mut self, position: Option<yi_types::config::RewriteLength>) {
        self.composer.rewrite.pick(position);
        self.scheduler.request();
    }
    pub fn pane_row(&self, y: u16) -> Option<Option<(usize, Option<&str>)>> {
        let rows = &self.pane_rows;
        let row = rows.rows.get(usize::from(y.checked_sub(rows.top)?))?;
        Some(row.as_ref().map(|row| (row.0, self.history.source(row.0))))
    }

    /// Each run chip on the last paint: where it stands, and the cell and ordinal naming the
    /// shell block it runs; the block itself is read once, on the press.
    pub fn run_chips(&self) -> Vec<(Rect, usize, usize)> {
        let rows = &self.pane_rows;
        rows.rows
            .iter()
            .enumerate()
            .filter_map(|(at, row)| {
                let (cell, chip) = row.as_ref()?;
                let (ordinal, from, wide) = (*chip)?;
                let y = u16::try_from(at).ok()?.checked_add(rows.top)?;
                let x = u16::try_from(from).ok()?.checked_add(rows.left)?;
                let wide = u16::try_from(wide).ok()?;
                Some((Rect::new(x, y, wide, 1), *cell, ordinal))
            })
            .collect()
    }

    /// The drawn row under a pointer at `at`, with its cell, when that cell opens on a press.
    pub fn open_row_at(&self, at: Option<(u16, u16)>) -> Option<(usize, usize)> {
        let (x, y) = at?;
        let rows = &self.pane_rows;
        let across = usize::from(x.checked_sub(rows.left)?);
        let down = usize::from(y.checked_sub(rows.top)?);
        if across >= self.content_width() {
            return None;
        }
        let (cell, _) = rows.rows.get(down).copied().flatten()?;
        self.history.can_open(cell).then_some((down, cell))
    }

    /// Moves the pointer; true when the row it lights changed, so the caller paints again.
    pub fn hover_at(&mut self, at: Option<(u16, u16)>) -> bool {
        let moved = self.open_row_at(self.hover) != self.open_row_at(at);
        self.hover = at;
        moved
    }

    /// A press on transcript cell `index` opens it whole where it stands, or folds it back.
    pub fn toggle_open(&mut self, index: usize) {
        self.history.toggle(index);
        self.scheduler.request();
    }
    pub fn history_stamp(&self) -> (u64, u64) {
        self.history.stamp()
    }

    pub fn chip_picture(&self, cell: usize, ordinal: usize) -> Option<(&str, &str)> {
        match self.history.pictures(cell).get(ordinal)? {
            Content::Image { data, mime_type } => Some((mime_type, data)),
            _ => None,
        }
    }

    /// The block the nth chip of `cell` stands for, parsed from the answer once.
    pub fn chip_block(&self, cell: usize, ordinal: usize) -> Option<crate::markdown::Block> {
        if !self.history.pictures(cell).is_empty() {
            return self.chip_picture(cell, ordinal).map(|(mime, data)| {
                crate::markdown::Block::Picture(mime.to_owned(), data.to_owned())
            });
        }
        crate::markdown::chip_blocks(self.history.source(cell)?)
            .into_iter()
            .nth(ordinal)
    }
}
