---
version: 0.1470.0
issue: Closes #2923
raise: tests +135, crate runtime +3
cut: none crates/cli/src/shells.rs
shares: #2810 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2817 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2818 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2822 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2823 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2861 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2865 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2866 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2868 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2869 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2926 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2929 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2931 separate lines of shells.rs and the integration test list; a merge keeps both
shares: #2934 separate lines of shells.rs and the integration test list; a merge keeps both
---

The `self-repair` skill is now hidden everywhere Yi lists skills when `yi.source` is not set, not only in the prompt's catalog. Before, `read("yi://skills")` still listed it with no source configured, which pointed a session at a fix path it had no source to take. A new journey runs the shipped binary with and without the key and checks the skill index, the `Yi source:` line, and the note on a plain block on the user.
