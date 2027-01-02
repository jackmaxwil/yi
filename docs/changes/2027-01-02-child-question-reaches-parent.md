---
version: 0.1670.0
issue: Closes #3350
raise: tests +8
cut: none crates/runtime/src/ask_user.rs
cut: none crates/runtime/tests/recursion_e2e.rs
shares: #3348 recursion_e2e.rs: this branch changes the question tests' child, #3348 the service restart tests; the two merge clean
shares: #3344 recursion_e2e.rs: this branch changes the question tests' child, #3344 one line in each of three sandbox tests; the two merge clean
---
**A subagent's question reaches the agent that started it again.** In Auto and Yolo a subagent that
called `ask_user` was told "Nobody is attached to answer" and went on with its own guess, although
its parent was there to ask. The parent is asked first now, in every mode; only a root session that
nobody attends goes on with the default. The tests had missed it because their subagent ran with no
permission mode at all; it now runs in Auto, as a real one does.
