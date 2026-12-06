---
version: 0.1311.0
decisions: D788, D789
decision: A spawn is refused only on memory or disk, and a loaded host rides the spawn's reply | the load average counts every job on the machine, so a browser, another lane's dist build and a guardrail scan refused child fan-out on a box with idle capacity, and every refusal incident recorded beside the gate was a false one | restore the load branch in admission::admit and drop note_next's host line from SubagentHost::spawn
raise: comments +6
raise: crate runtime +68
raise: tests +114
decision: A session weighs the children it holds, not itself, against the family cap and the host gate | the root's own kernel is filed in the same family map as its children's, so a session with no children read as one live, the first-child carve-out could never apply, and reaping a child could never lift the count to zero | count KernelServiceMap::live instead of children in SubagentHost::spawn and drop the own-name field
cut: crates/runtime/src/admission.rs | return refuse(Resource::Cpu, load, load_cap, live); | the gate reports a loaded host to the spawner instead of refusing it
cut: crates/cli/tests/acp_host.rs | let refusal = reply["error"]["message"].as_str().unwrap_or_default(); | the drive reads the notice in the reply, so there is no refusal message left
cut: crates/runtime/src/subagent.rs | fn note_next(reply: &mut Map<String, Value>, line: &str) { | moved verbatim to subagent/report.rs, which now owns the reply's shape
shares: #2660 it rewires the rule engine inside attach_runtime; this branch adds RuntimeWiring::own_name beside owns_plan, so the two hunks never meet
---

A spawn no longer dies because the machine is busy. The gate keeps what a child cannot start without, free memory and free disk, and the reply now carries the load average, so the model sees a busy host and keeps its own fan-out small instead of losing the turn to a refusal.

The count behind both the family cap and the gate is now the children a session holds. The root's own kernel is a member of that shared map, so every session reported one live child while it had none: on a Mac at load 258 on 16 processors, every spawn returned `NoRoom ... with 1 live` and `rlm.status()` was empty. Reaping a child lowered the count to one and no further, which made the refusal's own advice useless.

Measured on that host: 258 of load against a cap of 64, and the spawn the refusal blocked cost a turn while the lanes claimed from the same box without complaint, since a lane passes a live count of zero.
