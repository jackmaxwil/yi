---
issue: Refs #2682
shares: #2705 the compaction trigger builds on the session-tools branch; this PR does not rework its lines
shares: #2726 the compaction reserve shares additive runtime seams with the rewind changes
shares: #2728 the compaction reserve shares additive runtime seams with the task-board changes
cut: none crates/context/tests/primitives.rs
cut: none crates/runtime/src/compaction.rs
shares: #2724 the compaction reserve adds one config/design paragraph beside this PR's changes
shares: #2656 the compaction reserve adds config keys beside this PR's settings changes
growth: +221 the derived reserve, the two breakers and the config keys; weighed deleting the usage level's wire name and kept it, because the status frame needs one word per level
raise: tests +143, comments +31, crate context +106, crate runtime +114, crate types +3
decision: compaction's reserve is the model's own output ceiling, capped at 20,000, plus the 13,000 the summary request needs, never below `compact.reserve` | a fixed 16,384 reserve let the summary request itself overflow on a model that writes 20,000 tokens, and the request that must fit is the summary | reversible through `compact.reserve`, which is the floor a config raises
ledger+: context P1–P19; prefix-aligned P7 | the reserve is the model's own output ceiling capped at 20,000 plus 13,000, never below `compact.reserve`; three failed summaries in a row, or three compactions refilled within three runs, pause auto-compaction with one notice until `/compact`; the status carries ok, warn, compact and blocked
---

Compaction's trigger was one number for every model. A session on a model that writes 20,000 tokens kept the same 16,384-token reserve as one that writes 4,000, so on the large model the summary request, the largest request a session makes, could itself reach the provider's wall. The reserve is now the model's own output ceiling, capped at 20,000, plus the 13,000 the summary request needs, and never below `compact.reserve`. The same reserve moves the ceiling's floor, the rescue's room, and a child's fork budget, so a ceiling under what a compaction keeps can no longer make every request summarize again.

A session that cannot summarize no longer spends a request per prompt. Three consecutive failures stop auto-compaction, and three compactions whose gaps were all three runs or fewer mean the work is undone as fast as it is made and stop it too. Both are auto-only: `/compact` clears them and tries once more. Each pause queues one line naming the lever, so a session that has gone quiet says why.

The status a surface reads now carries the level: ok, warn, compact, blocked, with the warning 20,000 tokens below the trigger and the wall 3,000 below the window. The keys `compaction.reserve`, `compaction.keepRecent` and `compaction.enabled` join `compaction.at`; each absent keeps the value above, so a config that names none compacts exactly as it did.
