---
version: 0.1276.0
issue: Refs #2535
raise: crate runtime +12, tests +6, comments +2
shares: #2639 both edit crates/runtime/tests/lanes.rs; this one changes only the clean-submodule test
shares: #2614 both edit crates/runtime/tests/lanes.rs; this one changes only the clean-submodule test
---
Releasing a lane whose submodule is clean now frees the lane even when reading the submodule takes longer than three seconds. Before this change the release said "1 uncommitted path" and kept the lane as an orphan. The release counted the submodule's work under the three-second budget that keeps a claim's scan of every slot from stalling on a hung submodule git. A read that ran out of that budget counted as one dirty path. On a loaded machine an ordinary clean read crossed it, which is how `lanes::a_clean_submodule_frees_its_lane_and_an_edit_in_it_keeps_it` failed in a full-suite run (`left: "1 uncommitted path"`, `right: "0 uncommitted paths"`, 7.3 s against its usual 2 s). A release stalls no spawn, so it now reads the submodule under the same 120-second limit as every other git call. A claim's scan keeps the three-second budget: an unread slot is still never handed out.
