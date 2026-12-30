---
version: 0.1658.0
decisions: D989
issue: Closes #3324
decision: a run ends at its answer: Yi no longer reads the changes against every written rule or runs the repository's check itself before the end, and the rule reader, the asks and the `ask_user` timer that came with it go too (revokes D984, D985, D986, D987, D988) | the check ran for minutes after the answer with nothing on screen but the last tool's "Planning…", one new document set it off, and a stopped check was owed again by the next turn, which had changed nothing | revert this change
ledger~: extension system + yard + native voice/method | a model reads the committed file and a call its lines forbid is refused with the line, then asked about; a root run ends only once its changes hold to every written rule and Yi's own run of the repository's check passes (`harness::nested_instruction`, `harness::a_closed_path_is_refused_then_asked_about`, `harness::yi_runs_the_check_itself_on_the_tree_as_it_is`, `harness::finished_changes_are_read_against_every_written_rule`) | a clear repo rule refuses the matching call, and done waits for the discovered gate (`harness::nested_instruction`, `harness::clear_skip`, `harness::repo_gate_stop`)
revives: 2026-12-28-repository-rules.md crates/cli/tests/cli_surfaces.rs
revives: 2026-12-28-repository-rules.md crates/runtime/src/ask_user.rs
revives: 2026-12-28-repository-rules.md crates/runtime/src/harness.rs
revives: 2026-12-28-repository-rules.md crates/runtime/src/tools.rs
revives: 2026-12-28-repository-rules.md crates/runtime/src/wiring.rs
revives: 2026-12-28-repository-rules.md crates/runtime/tests/ask_user.rs
revives: 2026-12-28-repository-rules.md crates/runtime/tests/harness.rs
revives: 2026-12-28-repository-rules.md crates/types/tests/settings.rs
cut: none crates/cli/tests/acp_protocol.rs
cut: none crates/cli/tests/cli_surfaces.rs
cut: none crates/loop/src/config.rs
cut: none crates/loop/tests/loop_events.rs
cut: none crates/runtime/src/ask_user.rs
cut: none crates/runtime/src/classifier.rs
cut: none crates/runtime/src/goal/mod.rs
cut: none crates/runtime/src/harness.rs
cut: none crates/runtime/src/harness/finish.rs
cut: none crates/runtime/src/harness/judge.rs
cut: none crates/runtime/src/harness/reading.rs
cut: none crates/runtime/src/harness/trace.rs
cut: none crates/runtime/src/rules.rs
cut: none crates/runtime/src/session/finish.rs
cut: none crates/runtime/src/tools.rs
cut: none crates/runtime/src/wiring.rs
cut: none crates/runtime/tests/ask_user.rs
cut: none crates/runtime/tests/harness.rs
cut: none crates/tools/src/checkpoint.rs
cut: none crates/tui/src/question.rs
cut: none crates/tui/tests/question_card.rs
cut: none crates/types/src/config.rs
cut: none crates/types/tests/settings.rs
cut: none docs/YI_DESIGN.md
cut: none skills/yi/harness/SKILL.md
shares: #3323 crates/runtime/src/permission.rs: this branch only puts back the text from before #3320, and the two merge clean
shares: #3284 harness.rs, its tests, YI_DESIGN.md and the harness skill: this branch puts back the text #3284 was cut from, and the two merge clean
---
**A turn ends when its answer does.** Since 0.1657.0 Yi read the changes against the repository's
rules and ran its whole check after the final answer, before the turn could end. The screen showed
only "Planning…" for up to ten minutes, a single new document was enough to start it, and stopping
it made the next turn start it again. That change is taken back whole: the rules reader, the check
at the end, the questions about protected files, and the five-minute timer on a question.
