---
version: 0.1554.0
decisions: D909, D910, D911
ledger~: todo tool + loop coupling | a work call that names none is sent back while a listed item is open | a work call that names none counts toward the running item, gets a `[todo: …]` note once per running item and does not finish it
ledger~: todo tool + loop coupling | and the environment block; | and the environment block, whose `todos:` line names the running item and the open ids;
decision: the todo list's live ids ride the environment block's `todos:` line, not the tool schemas | D382 keeps the tool table byte-constant so the cached prefix holds, and the environment block is rendered after the cache marks | restore `header` in environment.rs and delete text::env_line
decision: a work call with no `todo` gets one note per running item and does not finish the row (amends D695) | no refusal existed in the code and a refused call costs a turn | delete note_unnamed and the noted slot in ride.rs
decision: `answer` closes the running item only with a held proof for it, as the only open item, not a drive row, check green or absent, and not under Problem: or Ready: (amends D695) | closing unfinished work on the summary text would tick rows no call proved | remove answer_adoption in ride.rs
shares: #3145 crates/runtime/src/tools.rs: this branch edits one line in validate (skip the template echo when the reason already shows a call)
shares: #3141 crates/runtime/src/tools.rs: this branch edits one line in validate (skip the template echo when the reason already shows a call)
shares: #3136 crates/runtime/src/tools.rs: this branch edits one line in validate (skip the template echo when the reason already shows a call)
cut: crates/runtime/src/prompts/doctrine.md | - pending → running: name the item on its first call. One item runs at | the section is rewritten compactly; the environment block's `todos:` line and the tool's `next:` lines carry the mechanism
cut: crates/runtime/src/prompts/doctrine.md | every item the user named, each as its own todo, verbatim | the rewritten section keeps the no-summary rule in one line
cut: none crates/runtime/src/todo/tool.rs
cut: none crates/runtime/src/ride.rs
cut: none crates/runtime/src/todo/coupling.rs
cut: none crates/runtime/src/todo/text.rs
cut: none crates/runtime/src/environment.rs
cut: none crates/runtime/src/spec/mod.rs
cut: none crates/runtime/src/spec/tool.rs
cut: none crates/runtime/src/prompts/identity.md
cut: none crates/runtime/src/tools.rs
cut: none scripts/guardrails/baselines/tool_surface.json
raise: crate runtime +97
raise: tests +204
---

The todo list's live ids now ride the environment block's `todos:` line
(`text::env_line`) instead of the tool schemas, so the tool table stays
byte-constant and the cached prefix is never rewritten. A work call with no
`todo` field gets one `[todo: …]` note per running item and does not finish
the row; `answer` closes the running item only with a held proof, as the
only open item, not a drive row, check green or absent, and never under
`Problem:` or `Ready:`. The todo schema requires `op`, its descriptions and
the doctrine/GUIDE/prelude/nudge texts are shortened and corrected, and the
spec prelude carries the artifact and one-shot freeze rules.
