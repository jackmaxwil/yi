---
version: 0.1587.0
issue: Closes #3179
raise: crate cli +1, crate runtime +11, crate tools +16, tests +78, comments +4
cut: none crates/runtime/src/plan/done.rs
cut: none crates/runtime/src/plan/snapshot.rs
shares: #3141 this branch edits the snapshot lines of wiring.rs, two plan tests and one sentence of the plan section, none of which that branch touches
---
A plan step's finish is no longer thrown away because Yi wrote its own files while the step's check ran.

- The snapshot a verification is pinned to now leaves out the session dir as well as the plan store, wherever the project holds them. With a relative `--session-dir` the child's last session line could land during its own check; the tree moved, the verdict was discarded as stale and the step stayed running. A path under the session dir is therefore no longer in the copy a check runs in.
- The excluded paths are dropped from a copy of the shadow index, not the index a turn's own capture stages into. A turn's capture between the drop and the tree used to put the plan store back.
- The drop no longer fails when a journal grew after it was staged.
- The error names what moved, such as `done for "x" is stale: the workspace changed`, instead of always `the todo moved on`.
