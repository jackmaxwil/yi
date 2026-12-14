---
version: 0.1523.0
issue: Closes #3036
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/changes/pane/lines.rs
ledger+: desktop app | a chat's Changes pane leads with the files the chat itself edited, from its own tool calls, each write's diff in order and an edit in another checkout named on its header; a held line of them is found as its file's line (`changes::pane::tests::changes_lead_with_what_the_chat_itself_edited`, T0)
---
A chat's Changes pane leads with what the chat itself edited (the owner's simulator session of
2026-12-13).

- The files the chat wrote, from its own tool calls, head the pane under their own heading:
  one file with each write's diff in order, so they stay once committed or written elsewhere.
  A refused write adds nothing.
- A file the chat edited in a checkout other than its own folder names that checkout on its
  header.
- A held line among the chat's edits, or a held word inside a diff line, is found as that line
  for its menu, not as a file named after it.
