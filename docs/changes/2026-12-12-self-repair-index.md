---
issue: Closes #2923
raise: tests +135, crate runtime +9
cut: none crates/cli/src/shells.rs
---

The `self-repair` skill is now hidden everywhere Yi lists skills when `yi.source` is not set, not only in the prompt's catalog. Before, `read("yi://skills")` still listed it with no source configured, which pointed a session at a fix path it had no source to take. A new journey runs the shipped binary with and without the key and checks the skill index, the `Yi source:` line, and the note on a plain block on the user.
