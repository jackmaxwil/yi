use super::App;
use crate::cell::Cell;
use crate::motion::elapsed_ms;

impl App {
    /// One dim row closes a turn with what it cost, so the price of an answer is read
    /// where the answer is, not only in the status bar.
    pub(super) fn commit_turn_footer(&mut self) {
        let crate::status::TokenTally { input, output, .. } = self.turn_tokens;
        if self.turn_tools == 0 && input == 0 && output == 0 {
            return;
        }
        let tools = usize::try_from(self.turn_tools).unwrap_or(usize::MAX);
        let kinds: Vec<String> = self
            .turn_kinds
            .iter()
            .map(|(verb, count)| format!("{verb} {count}"))
            .collect();
        let head = if kinds.is_empty() {
            crate::cell::count_label(tools, "tool")
        } else {
            kinds.join(" · ")
        };
        let elapsed = crate::cell::elapsed_label(elapsed_ms(self.turn_started, self.clock.now()));
        let mut text = format!("{head} · {elapsed}");
        // A time, not a share: `model 85%` read as a cache rate. A turn with no tools is all
        // model time, so it says nothing more.
        if self.turn_tools > 0 && self.model_ms > 0 {
            let model = crate::cell::elapsed_label(self.model_ms);
            text.push_str(&format!(" (model {model})"));
        }
        text.push_str(&format!(
            " · {} in / {} out",
            crate::status::fmt_tokens(input),
            crate::status::fmt_tokens(output),
        ));
        if let Some(cache) = self.turn_tokens.cache_label(self.requests > 1) {
            text.push_str(&format!(" · {cache}"));
        }
        if let Some(cost) = self.turn_spent.label() {
            text.push_str(&format!(" · {cost}"));
        }
        let closed: Vec<_> = self
            .claims
            .iter()
            .filter(|claim| !self.claims_before.contains(&claim.label))
            .collect();
        let observed = closed.iter().filter(|c| c.observed.is_some()).count();
        if closed.len() > observed {
            let claimed = closed.len() - observed;
            text.push_str(&format!(" · done {observed} observed, {claimed} claimed"));
        }
        self.commit_cell(&Cell::Footer { text });
    }
}
