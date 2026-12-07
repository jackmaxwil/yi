use ratatui::layout::Rect;

impl super::App {
    /// A click on a drawn completion row takes that row, as Tab takes the highlighted one.
    pub fn click_assist(&mut self, index: usize) -> bool {
        if !self.composer.assist.select(index) {
            return false;
        }
        let accepted = self.accept_assist();
        if accepted {
            self.sync_assist();
        }
        accepted
    }

    /// The completion rows the last paint put on screen, for a host that draws the pane.
    pub fn take_assist_hits(&mut self) -> Vec<(Rect, usize)> {
        std::mem::take(&mut self.assist_hits)
    }

    pub(crate) fn accept_assist(&mut self) -> bool {
        let (row, col) = self.composer.textarea.cursor();
        let text = self.composer.text();
        let at = crate::assist::At {
            text: &text,
            row,
            col,
            cwd: &self.options.cwd,
            typed: true,
        };
        let act = self.composer.assist.tab(&at);
        self.composer.apply(act, row)
    }
}
