---
issue: Closes #3010
raise: comments +1
raise: tests +29
raise: crate acp +6
---
A prompt sent as several text blocks is stored with each block on its own line. Before, the
blocks were joined with nothing between them, so "Only for this session" and "Reply with one
word" were stored, sent to the model and shown on every client as "Only for this sessionReply
with one word". A block that follows whitespace is joined as before.
