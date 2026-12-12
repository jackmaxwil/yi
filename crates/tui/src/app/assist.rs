use ratatui::layout::Rect;

impl super::App {
    /// A click on a drawn completion row takes that row, as Tab takes the highlighted one,
    /// only while the row and the editor are the ones the frame drew.
    pub fn click_assist(&mut self, hit: &crate::assist::AssistHit) -> bool {
        let text = self.composer.text();
        let (row, col) = self.composer.textarea.cursor();
        if !self.composer.assist.click(hit, &text, row, col) {
            return false;
        }
        let accepted = self.accept_assist();
        if accepted {
            self.sync_assist();
        }
        accepted
    }

    /// Places the rectangles a press walks for the completion rows the frame drew. The painter
    /// only sees the pane; this is where its rows meet the screen.
    pub(crate) fn place_assist_hits(
        &mut self,
        labels: &[(usize, crate::assist::AssistHit)],
        bottom: Option<Rect>,
        area: Rect,
    ) {
        self.assist_hits.clear();
        let Some(bottom) = bottom else {
            return;
        };
        if self.bottom.is_some()
            || self.tree.is_some()
            || self.plan_tree.is_some()
            || !self.composer.assist_open()
        {
            return;
        }
        for (line, hit) in labels {
            let Ok(offset) = u16::try_from(*line) else {
                continue;
            };
            if offset < bottom.height {
                let y = bottom.y.saturating_add(offset);
                if y < area.bottom() {
                    self.assist_hits
                        .push((Rect::new(area.left(), y, area.width, 1), hit.clone()));
                }
            }
        }
    }

    /// The completion rows the last paint put on screen, for a host that draws the pane.
    pub fn take_assist_hits(&mut self) -> Vec<(Rect, crate::assist::AssistHit)> {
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
