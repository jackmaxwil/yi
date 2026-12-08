---
version: 0.1340.0
decisions: D815, D816
issue: Closes #2714
growth: +181 a held upgrade is one state struct, a two-second timer and one typed answer; weighed for deletion: a retry on session state changes (cut, it stalled when a turn reported idle before its worker stopped counting it), a `wait` flag (cut, every whole-server upgrade waits), early per-root moves (cut, a root would run a newer build under the old server), and the `yi doctor` row (kept, #2714 asks for it, about 25 lines)
raise: tests +196, comments +12, crate acp +110, crate cli +54, crate types +17
decision: a server upgrade a blocker refuses is held instead: the request is refused at once with what it waits on (error `data`, `AcpUpgradeWaiting`), `initialize` names the same list under `_meta.yi.upgrade` and `yi doctor` prints it, and the upgrade is tried again every two seconds until one attempt finds every root idle and hands over; new turns are never held back for it, client requests are served while an attempt only asks, no root moves early, and there is no `wait` flag, since every whole-server upgrade waits | someone who runs `yi update` mid-turn should not have to come back and retry (#2714); a retry on state changes stalled for good, since a turn reports idle before its worker stops counting it and a job or console cell ends with no report; a root moved early would run a newer build's worker under the old server, which the server's pinned image exists to prevent; a held answer in the success shape would read as "moved" to an older client | refuse instead of holding: return `Then::Retry` for blockers in `attempt`
decision: `acceptKernelLoss` on `_yi/worker_replace`, and `yi worker replace --accept-kernel-loss`, lift exactly one blocker, a kernel variable its snapshot cannot hold, which never clears by waiting; nothing sets it but a person's explicit choice, it holds only for the file it was given for, and it is refused beside `--binary`, which moves one root | a generator or an open handle bound in the kernel would otherwise hold an upgrade forever | drop the flag; the blocker then holds until the kernel is restarted
ledger~: daemon (ACP-router supervisor + worker/root) | a blocker in any root refuses it by name and leaves every worker as it was | a blocker in any root holds it, named in the answer, in `initialize` and in `yi doctor`, with every worker left as it was, and it runs at the first retry, two seconds apart, that finds every root idle
ledger~: daemon (ACP-router supervisor + worker/root) | `serve_handover::a_running_turn_refuses_the_upgrade_by_name` | `serve_handover::a_running_turn_holds_the_upgrade_until_it_ends`, `serve_handover::a_kernel_variable_that_cannot_be_saved_holds_the_upgrade_until_its_loss_is_accepted`, `serve_handover::doctor_against_a_stale_idle_server_moves_nothing`
shares: #2724 this branch is stacked on it and changes its handover module, its journey and its design row; it merges after #2724
shares: #2736 both edit crates/acp/src/lib.rs, crates/cli/src/doctor.rs, shells.rs, the cli integration test list and docs/YI_DESIGN.md: this stack adds the server handover and its held upgrade, #2736 the config fallback; whichever lands second merges main
shares: #2729 both edit docs/YI_DESIGN.md: this stack adds the `_yi/worker_replace` row, #2729 the compaction trigger; whichever lands second merges main
shares: #2726 both edit crates/types/tests/wire_roundtrip.rs: this stack adds the handover record's round trip, #2726 rewind turns; whichever lands second merges main
cut: none crates/cli/src/args.rs
---

A server upgrade no longer gives up when a project is busy. `yi update` and `yi worker replace` say at once what the upgrade waits on, for example a session running a turn, and the server moves onto the new build by itself once those finish: it checks again every two seconds, asking every project without holding anyone up, and the first check that finds every project idle hands over. Nothing is interrupted and new turns start as usual while it waits. A client connecting in the meantime is told the same list in `initialize`, and `yi doctor` prints it beside the server's version.

A Python variable the kernel's snapshot cannot save, such as a generator, would hold an upgrade forever, since the restart would lose it. `yi worker replace --accept-kernel-loss` accepts that loss explicitly and lifts that one blocker, for the build it was given for; nothing else sets it.

`yi doctor` reads the server without moving it: its `initialize` carries `_meta.yi.probe`, which the server answers itself, so a health check against a stale install with every project idle never retires a worker.

A client that predates this change reads the held answer as an error with the same list in its message, rather than as a server that moved.
