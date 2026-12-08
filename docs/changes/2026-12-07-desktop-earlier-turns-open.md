---
version: 0.1339.0
issue: Refs #2369
shares: #2697 adds three lines to messages.rs and tests to pane/tests.rs; both merge with this branch without conflict
shares: #2692 adds three lines to messages.rs; merges with this branch without conflict
shares: #2691 adds three lines to messages.rs; merges with this branch without conflict
shares: #2690 changes the reply drawing in messages.rs, not the turn layout; merges with this branch without conflict
cut: desktop/crates/panes/src/chat/messages.rs | pub const MAX_FOLDED: usize = 50; | every earlier turn is drawn open and only those near the window are laid out, so the chat needs no cap on earlier turns
cut: desktop/crates/panes/src/chat/messages.rs | "[…] {} of {} earlier turns folded here; the thread's history shows the rest", | with no cap there is no cut for the notice to name
cut: desktop/crates/panes/src/chat/pane/tests.rs | has(&tree, "[…] 50 of 1999 earlier turns folded here"), | the notice it pinned is gone with the cap; the test now scrolls to the first turn instead
ledger~: desktop app | a host note or a shown custom message is a row of its kind in the chat | every turn of a thread is drawn open in the chat under the line that says what it asked, its steps and its time, a press on the line folds the turn to it and opens it again, and only the turns near the window are laid out (`chat::pane::tests::a_finished_turn_shows_under_what_it_asked_and_folds_on_a_press`, `chat::pane::tests::a_two_thousand_turn_thread_opens_at_its_tail_and_scrolls`, `chat::pane::tests::agents::a_child_still_working_under_an_earlier_turn_keeps_its_clock`, T0); a host note or a shown custom message is a row of its kind in the chat
---
Yi Desktop's chat now shows every earlier turn of a thread open, where it folded each one to a
single line and drew only the latest turn whole. Scrolling up through a thread reads its earlier
answers, tool steps and reasoning instead of a column of stubs, as the terminal app's scrollback
always has.

- The line that used to stand for a folded turn stays above each turn as its divider: what was
  asked, its step count and its time. A press, or Return on it, folds that turn to the line; a
  second press opens it again.
- The chat lays out only the turns near what is on screen (Rune's `virtualize` on the
  conversation's growth stack, one keyed row a turn), so a thread of thousands of turns opens at
  its tail without drawing its start.
- A finished turn is kept between frames and built again only when what it shows changes; a
  turn whose step or child is still running is built every frame, so its clock keeps moving.
- The cap of fifty earlier turns and its notice are gone from the chat: every turn is reachable
  by scrolling. The full-screen document view keeps its one-line turns.
