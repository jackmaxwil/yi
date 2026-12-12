---
version: 0.1437.0
decisions: D869
issue: Closes #2903
growth: +530 src, terminal auto decisions, recovery metadata, egress judgment and turn control; repeated interactive approval plumbing and obsolete auto-delay test lines were deleted
raise: crate loop +4, crate permission +103, crate runtime +417, tests +353
decision: Auto is a total Run-or-Refuse state machine, with classifier approval only for contained uncertain calls, structured agent/operator remedies, turn-scoped egress caching and a three-refusal last-word breaker | the owner should never choose a permission option in auto, and containment must not hide a route change or dead-end a headless model | restore the auto Contain and run_ask paths, pending egress asks and protected-ref prompts; amends D15, D26, D205, D206, D207, D301, D331 and D530
ledger~: permission modes/rules/holds, deterministic auto | destructive asks, unknown is contained under Seatbelt on macOS and asked elsewhere | Auto never asks a person: static allows run, an explicitly enabled classifier may approve uncertain calls contained, and every other refusal carries agent or operator recovery; egress verdicts last one turn, protected refs refuse at the outbox, and three consecutive refusals force the final answer (`classifier_e2e`, `auto_egress_verdicts_are_cached_only_for_the_turn`, `auto_refuses_protected_refs_without_asking_or_moving_them`, `the_refusal_breaker_skips_the_fourth_call_in_one_batch`)
cut: none crates/cli/tests/cli_surfaces.rs
cut: none crates/cli/tests/container_root.rs
cut: none crates/cli/tests/launch_wall.rs
cut: none crates/cli/tests/tui_drive.rs
cut: none crates/permission/src/decide.rs
cut: none crates/permission/src/safety.rs
cut: none crates/permission/tests/decide.rs
cut: none crates/permission/tests/safety.rs
cut: none crates/runtime/src/gate.rs
cut: none crates/runtime/src/permission.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/runtime/tests/classifier_e2e.rs
cut: none crates/runtime/tests/gate_battery.rs
cut: none crates/runtime/tests/git_lane.rs
cut: none crates/runtime/tests/kept_rules.rs
cut: none crates/runtime/tests/permission_scope.rs
cut: none crates/runtime/tests/sandbox_seam.rs
cut: none crates/runtime/tests/session_faux.rs
cut: none docs/YI_DESIGN.md
shares: #2885 the runtime tools edit adds one contained-refusal result block, independent of its tools work
shares: #2869 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2868 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2866 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2865 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2861 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2823 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2822 the YI_DESIGN section 8 rewrite is independent of its documentation edit
shares: #2817 the YI_DESIGN section 8 rewrite is independent of its documentation edit
---

Auto no longer turns uncertainty, a sandbox failure, an unlisted domain or a protected push into a
question. Unknown commands require a classifier allow and a real sandbox. Destructive, host-needed,
credential-suspicious and client-owned calls never obtain host authority from the classifier. A
missing classifier, low confidence or unavailable service is a terminal refusal with a recovery,
not a person-shaped fallback.

Every refusal says who can recover and how. Agent remedies split compounds or move writes into the
workspace or tmp. Operator remedies stop the operation and name exact configuration or pin repairs;
the model cannot apply them to itself. The first sandbox failure now carries its remedy, and auto
never widens or escapes on a later call.

Egress verdicts use the full decision input and expire at turn end. Protected refs are judged at the
outbox, with branch-versus-tag-specific recovery. Three consecutive policy refusals force the
last-word path even when an ordinary model response arrives, and a real four-call session test
proves the remaining calls do not execute.

Seen red: unknown commands ran contained without classifier review; destructive calls reached the
classifier and person; protected refs moved after an auto approval; no-sandbox approval selected the
host; an approved Makefile's first sandbox refusal offered only a later question; four-call batches
ended with an ordinary answer instead of the breaker response. Parser fixtures showed a `sed`
expression and a bare `/` read as paths, while `-f` still names a script file. Interactive approval
fixtures moved to Ask mode, where that behavior remains supported.
