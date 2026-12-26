---
version: 0.1592.0
issue: Closes #3192
shares: #3141 its draft of 2026-12-21 also edits the chat's pane, composer and view files; each change here is a few lines in them
shares: #3191 this branch is stacked on it
cut: none desktop/crates/panes/src/chat/pane.rs
cut: none desktop/crates/panes/src/chat_doc/view.rs
---
In the desktop and phone apps the message box stays where it is as a chat reaches its newest line. It used to jump to the place of the "Jump to latest" button, beside a fading copy of itself, and slide home over a third of a second. It did the same as the bar for a lost server, or a note about a picture, came and went above it.

"Jump to latest" now floats over the foot of the conversation, so the text no longer moves when it appears or goes.
