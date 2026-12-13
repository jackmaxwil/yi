---
version: 0.1474.0
decisions: D880
issue: Closes #2919
cut: crates/console/src/render.rs | format!("❯ {} · {child}", label_of(sessions, session, width)), | a tab names the task a person pressed, never a session label and an id
cut: crates/console/src/app/chat.rs | self.fan_out(id, || { | the child branch's fan-out and pick handle moved to app/child_pane.rs, where the routing lives
cut: crates/console/src/app/mouse.rs | return; | the press dispatcher's tail arms moved into press_more to stay under the function ceiling
cut: crates/tui/src/render.rs | clear_screen(terminal); | the screen clear moved to the terminal module
cut: crates/tui/tests/child_rows.rs | ended + 1 - landed, | the table keeps landed children now, so the old count is gone
cut: crates/tui/tests/tui_e2e.rs | "a box landing below a scrolled view moves nothing" | an ended child keeps its row, so the view moves by the row it adds
cut: desktop/crates/panes/src/chat/messages.rs | use std::hash::{Hash, Hasher}; | the pane's rows cache on the transcript freshness fact instead of a hash
raise: comments +22, crate console +390, crate tui +186, tests +185
growth: +576 the press and hover on a subagent's roster row and the pane it opens: console +390 (child_pane.rs and its routing, the press walk split into press_more to stay under the function ceiling, the row hits in hit.rs, chrome.rs and render.rs) and tui +186 (each child row's rectangle and tint in roster.rs, hits.rs and render.rs, child_spot and bind_child in pane.rs, the picked-row open in asks.rs); about 230 of it are in-crate tests that read private hit and pane state (mouse.rs, child_pane.rs, children/tests.rs). Weighed for deletion and cut, -27 together: the screen clear #2908 and #2911 also moved out of render.rs is one Terminal method all three call, lines_with folded into the one version that reports rows, and the two roster mouse tests share their paint-and-offer setup. The permission-ask block moved from chat.rs to app/asks.rs, +15 lines of imports, so chat.rs stays under its 1,000-line no-growth mark once main's replay merge lands. Weighed and kept: integration tests in place of the in-crate ones, which cannot reach the hit table or a pane's chat without widening the crate's public surface
decision: a finished subagent keeps its table row after its card lands in scrollback | the owner asked to click finished and errored subagents, and a row that leaves the table cannot be clicked | restore the committed_tasks filter in roster()
shares: #2911 concurrent edit of the tui render and app files; it stabilises the final answer, this adds a roster row and a child pane, and neither drops the other's lines
shares: #2908 concurrent edit of the console's press walk; its arm is a cut result under the pointer, mine is a subagent row, and the two sit beside each other in one match
shares: #2907 concurrent edit of the desktop chat pane; it offers the next list item in the composer, this fixes what the pane replays and caches
shares: #2869 concurrent edit of the desktop chat messages; it carries ACP over the Noise channel, this keys the pane's rows on the transcript fact
shares: #2867 concurrent edit of the desktop chat pane and messages; it runs the grid on iPad, this caches a pane's rows
shares: #2862 concurrent edit of the desktop chat pane and messages; it draws a narrow window as one pane, this caches a pane's rows
shares: #2818 concurrent edit of the console's app and model; it reaches a Tailscale peer, this adds a pane kind and its routing
---

A subagent's row in the agents table answers the mouse now, in the terminal app that `yi tui`
launches: hover tints the name and turns the pointer into a hand, and a press opens that
subagent's transcript in a pane beside its parent's chat, titled with the task's name. A second
press brings the same pane forward instead of making another.

The pane is a pane of its own kind, `PaneContent::Child`. A session's events are copied to every
pane bound to that session, so a filter on a pane's own port could never see them; the routing
sits where events are delivered, and the parent-only updates skip a child's pane. Rows are
measured as they are painted, so each row carries its own rectangle, and a subagent keeps its row
after its card lands in scrollback, so a finished or errored subagent stays there to be clicked.
That last part revises a settled rule, and it is the decision line above: until now a landed
child left the table, and tests pinned it.

The Desktop's three fixes ride along: a freshness fact on a transcript, no second replay for a
subagent the app already holds whole, and a cached message list per pane.

Still owed, in the plan under `docs/plans/`: the bounded first paint with its row cache and its
timing line, the single-view app's click, and the scroll anchor staying still when a roster row
arrives while the view is scrolled up.
