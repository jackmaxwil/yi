---
version: 0.1509.0
issue: Closes #3010
shares: #3000 it adds a resume test to crates/cli/tests/acp_protocol.rs; this branch adds one prompt test beside the resource-link one
raise: comments +1
raise: tests +31
raise: crate acp +3
---
A prompt sent as several text blocks is stored with each block on its own line. Before, the
blocks were joined with nothing between them, so "Only for this session" and "Reply with one
word" were stored, sent to the model and shown on every client as "Only for this sessionReply
with one word". A block that follows whitespace is joined as before.
