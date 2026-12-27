---
version: 0.1616.0
decisions: D943
issue: Closes #3254
growth: +200 the ending table, its three surfaces and per-reply billing; the respawn advice, the completed-only billing loop, the record's attributed flag and five skill sections are deleted, and what is left is one function a cause
raise: tests +245, comments +15, crate runtime +180, crate types +18
cut: none crates/runtime/src/prompts/orchestrate.md
cut: none crates/runtime/src/session/deadline.rs
cut: none crates/runtime/src/subagent/runs.rs
cut: none skills/yi/ipython/SKILL.md
cut: none crates/runtime/src/mailbox.rs
decision: A child that ended badly is continued by default and replaced by exception: every bad ending names one call on the notice, `result()`, `rlm.status` and `rlm.wait`, chosen from its cause by the hint graph | 35 of 36 children that ended badly in 300 recorded sessions were replaced, each new child reading again what the old one had read, because nothing said the old one was still there | delete the `child_ended` predicate, its edges and `subagent/ending.rs`
ledger~: kernel + ipython + rlm() subagents | one terminal update per exit; | one terminal update per exit; a bad ending names the one call that carries the work on, the same line in the finish notice, `result()`, `rlm.status` and `rlm.wait`, and that call as printed starts the kept child's next run (`child_ending::the_call_a_bad_ending_prints_runs_the_child_again`, T1); every reply is billed to the parent as it ends, a failed or interrupted child's included;
shares: #3262 its own paragraph of the design and of two skills
shares: #3261 its own paragraph of the design and of two skills
shares: #3260 its own paragraph of the design
shares: #3259 a new line in the test list, a new field in the shared test rig, its own paragraph of the design
shares: #3252 a new line in the test list, its own paragraph of the design
shares: #3247 its own paragraph of the design
shares: #3218 a separate function of the session file
shares: #3141 separate functions of the session file and its tests, its own paragraph of the design
---
A child whose run ends badly now tells its parent why and what to do next. The finish notice, the error from `result()` and the child's note in `rlm.status()` and `rlm.wait()` end in the same `next:` line. For a dropped connection, a stop, an output limit or a missing credential that line is `rlm.send(name, …, followup=True)`: the child keeps its transcript, so it carries on from what it has read. For a request the provider refused, a spent limit, a transcript that stopped saving or a child on another machine it is a new child with the old one's findings.

A run that ends without a reply reports its own cause. It used to report the ending of the run before it. A run the loop gave up at its output-limit strikes ends as `output_limit`, and one whose transcript could not be saved as `unsaved`; both used to read as finished or interrupted.

A follow-up now restarts a child that was cancelled, and its receipt says why when it could not start a turn. A message to a child on another machine is refused with that reason: it started a turn of the child's local copy on this machine's files.

A child's replies are billed to its parent as each one ends. A child that failed or was interrupted used to cost its parent nothing on the ledger.

Reaping a child moved from `mailbox.rs` to `subagent/retire.rs`, unchanged: the mail file was at its size ceiling.

The new `subagents` skill teaches briefing a child, what to do for each ending, limits, the brief report and a child on another machine; the last three moved there from `ipython`. `rlm.status` says 16 idle minutes, which is what the code does, where it said five.
