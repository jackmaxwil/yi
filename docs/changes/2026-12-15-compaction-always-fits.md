---
version: 0.1541.0
issue: Closes #3101
growth: +1186 compaction fitter in yi-context replaces count-based retry, no new dependency
raise: tests +136, crate context +596, crate runtime +590
cut: none crates/runtime/src/compaction.rs
cut: none crates/context/src/policy.rs
cut: none crates/context/src/serialize.rs
---
Compaction can now complete when the history exceeds the model window. A single charge function
in yi-context measures a request (system prompt, tools, tail, messages) with a session calibration
learned from provider usage. `fit_window` keeps whole messages newest-first at cut points, excerpting
an oversized message only at the start of the tail (head and tail with kept/total counts and a
history:// pointer), keeping tool calls with their results, and never returning over its budget.
The summarizer receives a request fitted to the summarizer's own window; a provider context error
is parsed for its window, requested and output numbers and the next attempt is rebuilt to a smaller
budget. A replacement (summary plus retained tail) is fitted to the loop model's window before it is
stored. Elision is rebuilt on the same fitter and applies whenever the next loop request would
exceed the window, including when the prior history began with a compaction; it no longer returns
empty when only pinned messages remain, and a tail-boundary oversized message is dropped rather than
excerpted so the elided view fits. The fixed reserve uses the output cap the provider actually
receives, and the cut search falls back backward to a valid cut point instead of history start. The
model-facing context gauge reads a live charge recorded at each loop boundary and clears when the
run ends. Existing tests updated: reserve arithmetic now counts 32768 output tokens, serialization
checks the new loud marker, and two in-loop cache tests use a window large enough for the fitted
request.
