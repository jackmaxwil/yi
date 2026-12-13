---
version: 0.1484.0
issue: Closes #2969
shares: #2968 one appended scene entry in chat/pane.rs and chat/pane/scenes.rs, apart from that PR's lines
shares: #2966 one appended scene entry in chat/pane.rs, apart from that PR's lines
shares: #2862 one appended scene entry in chat/pane.rs and chat/pane/scenes.rs, apart from that PR's lines
shares: #2867 one appended scene entry in chat/pane.rs, apart from that PR's lines
shares: #2920 one appended scene entry in chat/pane.rs, apart from that PR's lines
cut: desktop/crates/panes/src/chat/plan/panel.rs | .child(text("Dropped").font(BOLD).color(colour(tokens.dim))) | the owner does not want to see dropped todos; the side column and /plantree still list them
---
Desktop's plan panel, which the phone draws too, no longer draws a dropped step: the "Dropped" row and its reason are gone, and a group whose steps were all dropped is gone with them. The panel's count and beads already left dropped steps out, so "Plan 6 of 11 done" now stands over the eleven steps still in the plan and nothing else. A list with no step left open drew no panel before and draws none now, so a list of only dropped steps shows nothing. The side column and `/plantree` list every step on purpose and still show the dropped ones, and a `plan` call's own row in the thread still records the drop. The terminal and console keep #2891's rule: a dropped row for five seconds, then one count row.

The `chat/plan-swamped` scene draws the list a phone showed: six done, five open, nine dropped.
