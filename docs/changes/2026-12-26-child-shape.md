---
version: 0.1626.0
decisions: D952
issue: Closes #3255
raise: tests +129, comments +4, crate runtime +57, crate types +16
cut: none crates/runtime/src/subagent.rs
cut: none crates/runtime/src/subagent/service.rs
cut: none crates/runtime/src/subagent/trail.rs
decision: What a child was asked to be is stored with it: `rlm.run`'s keywords, less the context values its first message carries, plus the model, thinking and working directory they resolved to, on the `spawned` line in the parent's session file | A service kept a private copy so it could respawn, every other child kept none, and after a restart nothing on disk said which role, tools, walls or model a transcript had run under | The field is optional: a reader that ignores it reads the line as before, and dropping the write returns to the private copy
ledger~: kernel + ipython + rlm() subagents | a wall and the family cap | a wall and the family cap, each with a `description` that is its row and its name, any of them with an answer `schema` checked once and repaired once
---
A child can be described, and any child can be given the shape of its answer.

`rlm.run(brief, description="Port the panes")` is the child in a few words. It is the row in both
apps, and the child's name when no `name` was given. Before, the row and the name were the first
words of the brief, so a fan-out of five reviewers read as five copies of "you are a careful".
A row the plan starts carries its label.

`schema=` works for a full child too. The brief ends with the shape, a schema nothing could be
judged by is refused before the work starts, and a last reply that misses the shape gets one
repair turn. Before, only a reader or a worker took one, and 9 of 26 parents that asked a full
child's result for JSON were told "answered with text" after all of the work was done.

The parent's session file now keeps what each child was asked to be. A service respawns from that
one copy.
