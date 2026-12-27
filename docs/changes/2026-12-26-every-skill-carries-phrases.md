---
version: 0.1619.0
decisions: D945
issue: Refs #3253
shares: #2823 it edits the text of the pairing skill, this its phrases
raise: tests +155, crate runtime +1
decision: Every skill in this repository but the `har*` copies carries 12 to 24 phrases in `match_phrases:`, three at most of one word, no two of them the same request, and at least four `near_miss:` sentences that share a word with its phrases and must not fire one, and a test refuses one that does not | 45 of 65 shipped skills had no phrase at all, so no message could point at them however it was worded; with the phrases Yi finds a fitting skill for 135 of 200 held-back real messages instead of 74, and points wrongly on 41 of 323 instead of 24 | delete `every_skill_here_carries_phrases_that_fire_only_when_they_should`; a skill's phrases can be cut one at a time
ledger+: local skill matching | every skill in this repository but the `har*` copies carries 12 to 24 phrases and four near misses, held by `request_budget::every_skill_here_carries_phrases_that_fire_only_when_they_should`
---
Every skill Yi ships now carries phrases people type, so "why does it keep failing" finds `debug`, "wake me when it is done" finds `watch` and "pair my iphone" finds `pairing`. Before, 45 of the 65 could only be found by name or from the list.

The same goes for the skills this repository keeps for working on Yi. `write-skill` teaches the count, the ways to vary a phrase and how to try one against a near miss.
