---
version: 0.1620.0
issue: Closes #3253
raise: tests +55, comments +1, crate cli +22, crate runtime +45
cut: none crates/runtime/src/rollup.rs
ledger~: cross-session stats, observed prices and plan-op counters | and how many a read of that skill followed within 3 assistant turns; | and how many a read of that skill followed within 3 assistant turns, with a row for each phrase that pointed, the most ignored first (`rollup::a_phrase_reports_how_often_its_pointer_was_followed`, T0; taught: skill `write-skill`);
---
`yi stats --by skills` lists every phrase that pointed Yi at a skill, how often it did, and how often Yi then read the skill. The most ignored come first, so a phrase that is too loose is easy to find and cut. `--json` carries every row under `skills.phrases`.
