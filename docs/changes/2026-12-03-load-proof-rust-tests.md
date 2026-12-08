---
version: 0.1274.0
issue: Refs #2535
raise: crate runtime +33
shares: #2614 both edit crates/runtime/tests/lanes.rs (#2614 adds a test near 259, this two config lines near 4898); whichever lands second merges main
cut: crates/runtime/tests/permission_scope.rs | fn race( | the timed race of up to 20,000 calls is replaced by a swap at each open through the gate's seam, which outlived no timeout
cut: crates/runtime/tests/child_forks.rs | fn the_dep_info_count_holds_at_its_limit_and_refuses_one_past() -> TestResult { | moved to a unit test in lane/carry.rs at a cap of 3; 65,536 files outlived the timeout under load
---
Five Rust tests that failed under load on builders' machines and in the fixer's gate reruns now assert what they defend without depending on how busy the machine is. In each the code under test was right; the test's clock, its own workload or its fixture was the fault.

- `memory_journal::an_append_after_fifty_thousand_records_costs_what_the_first_one_does` compares an append at 50,000 records with one at 1,000, measured in the same run; the bound was 3x and a loaded runner measured 4x (5.0 ms against 1.3 ms), failing the fixer's rerun on #2532. An append reads only the journal's last record; replaying the 50,000 costs hundreds of times as much (1.18 s against 36 ms with the tail read switched off), so the bound is now 10x and still catches a replay.
- `sandbox_seam::a_thousand_spill_dirs_leave_a_contained_command_fast` asserted one walled echo under 200 ms by the wall clock (202 ms and 260 ms seen). It now times the same echo with no other sessions' spill dirs on disk, in the same run, and holds the 1,000-dir echo to 10x of it; a profile listing each dir fails it by not compiling at all.
- `permission_scope::a_link_swapped_after_the_check_reads_no_key` and `a_parent_swapped_after_the_check_reads_no_key` raced a swapping thread against up to 20,000 timed read calls and needed 2,500 swaps to land in the window, which ran past the test timeout on a loaded machine. They now make the swap at each open the read makes through the open gate's test seam, as the edit, grep and write tests already did: deterministic, and red within 40 ms when the read follows a link.
- `child_forks::the_dep_info_count_holds_at_its_limit_and_refuses_one_past` wrote 65,536 files to test the dep-info cap, past the timeout under load. The carry now takes its cap as a parameter internally, and a unit test holds a cap of 3 at three files and refuses at four, with the same refusal row and no target left behind.
- `lanes::a_question_git_could_not_answer_keeps_the_branch_and_says_why` makes 257 commits, which set off git's background gc; its repack raced the reap's diff (`Could not read <commit>`) in 2 of 40 runs under load, and the reap kept the branch for that reason rather than the one the test names. Yi's answer was right, since any failed git question keeps the branch; the test's repository now turns git's automatic gc off.
