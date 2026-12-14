---
version: 0.1527.0
issue: Closes #3040
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/changes/pane/lines.rs
cut: none desktop/crates/phone/src/start/far/tests.rs
ledger+: desktop app | Changes lists the commits made while the chat ran between its own edits and what is uncommitted, newest first, fifty at a time with Show more, and a press opens one's diff under it, on the Mac and from a phone through `_yi/commits` (`changes::pane::tests::changes_list_the_commits_made_in_the_chat_between_its_edits_and_the_uncommitted`, T0)
---
A chat's Changes now lists the commits made while the chat ran, between the chat's own edits and what is uncommitted: newest first, fifty at a time with Show more, and pressing one opens its diff under it. Desktop reads the commits with its own git; a phone asks the host through `_yi/commits`, and a host that predates the call shows none.
