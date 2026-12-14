---
version: 0.1507.0
issue: Closes #3009
shares: #2943 it adds the square-code fields to state.rs's Wire, the hidden-mark filter in messages.rs's `clean` and the hosts screen in root.rs; this branch changes the prompt queue, the answer and meta drawing and one `local_time` line, other functions
shares: #2939 it changes messages.rs's `clean` and adds pairing to root.rs's view and poll; this branch changes the answer and meta drawing and one `local_time` line in `init`
cut: none desktop/crates/panes/src/chat/composer.rs
cut: none desktop/crates/panes/src/chat/messages.rs
---
A phone draws a chat's answers, prompts and times as the person reads them (the owner's
simulator session of 2026-12-13).

- An answer is drawn once, as the reply it is. A model that wrote its answer beside the
  `answer` call showed it twice, there and in the reply the host appends with the same words;
  the call itself drew a tool card. The call now draws nothing and the appended reply is the
  answer, as the terminal UI draws it. Words beside the call that differ from the answer stay.
- A prompt sent to a session that runs nothing shows at once as the person's words, before the
  turn it starts arrives, instead of waiting in the queued row.
- A step's Open in IPython sits under its own row, above the children the step started, where
  it read as the child's. A Stop reads as the turn's quiet meta line with its time, not a
  warning.
- A chat's times read on the device's clock and time zone; scenes and tests keep UTC.
- A reply that is a lone number and a full stop, as a model answers a sum ("6."), draws as
  words: CommonMark read it as an empty list item.
- A chat's line drops the bare `0` when no context was counted (`turn 0 · $0.00`).
- On a phone every turn is open with no fold line over it, and a message draws no "you" or model
  line under it: a tap on a message shows its time, model and usage, and a second tap, or one
  anywhere off it, hides them. A screen reader hears them as the message's description. A Mac is
  unchanged.
- A reply's model is named without its build number ("DeepSeek V4.1 Flash", not "… 1017"), as
  the composer's chip already named it; the helper moved from the composer to the message code.
- A prompt stored in several text parts reads with a blank line between the parts, not run
  together.
- An open thought closes on a tap anywhere on it, and its header is a finger tall.
