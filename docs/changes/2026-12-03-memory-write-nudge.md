---
version: 0.1263.0
issue: Closes #2619
raise: tests +84, crate runtime +80
ledger+: host-written memory (one file per fact, hook index) | `# Memory` is a trusted slot from session start, and the first prompt spends at least three body caps on up to six strong matches
cut: crates/runtime/src/memory/ext.rs | hold; the same name updates, and await memory.forget("name") deletes a wrong one. | the save instructions moved from the untrusted memory block to the trusted session-start doctrine
cut: docs/memory.md | renders and writes every file. The only part that reaches a prompt is one untrusted yard block | the trusted write doctrine now reaches the prompt too
---

The write-memory nudge now mirrors Claude Code's memory section. `# Memory` is attached as a trusted `Rank::Doctrine` slot at session start, carrying the four note types, the instruction to check each user reply for content worth persisting, and the rule to save an explicit "remember this" immediately. The untrusted memory block no longer carries the save instructions, so the model is not asked to treat its own memory-writing rules as untrusted data.
The first prompt now spends at least three body caps and can give bodies to six notes, but a body needs at least a quarter of the best match's score; the row cap is eight. `evals/memory_inject.py` replay against the saved pre-focus fixture: 8,395 tokens against 9,735, recall@body 0.75 against 0.00, precision@body 0.24; against the previous focused build it was 9,455 tokens, recall@body 0.67 and precision@body 0.25.
The Claude Code binary was upgraded from 2.1.296 to 2.1.336 before reading its memory prompt.