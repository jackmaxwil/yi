---
version: 0.1233.0
decisions: D676
issue: Closes #2558
decision: a background job belongs to the session that started it: the kernel's `exec.tail`, `exec.poll`, `exec.kill` and `exec.release` answer only for an id that session's own `exec.spawn` returned, and any other id answers exactly as an unknown one (`no such job: N`); a parent reaches none of its children's jobs and a child none of its parent's or siblings', each reading its own through its own kernel (the `bash` tool's `job=`, `wait=` and the `wait` tool already read only the caller's own jobs by its `JobOwner`) | job ids are handed out in order and children run in their parent's process, so a child could loop `exec.poll` over ids and read the command and whole output of any other session's background job, and kill or release it; the owner's rule for this work: "Cost and safety first" | reversible by reading the id alone in `job_id_of` again
cut: none crates/runtime/src/kernel.rs
shares: #2555 both move `HostRegistry` out of kernel.rs into kernel/registry.rs, the same move; this change scopes the four exec verbs to the registry's own jobs, #2555 adds the wall table's gate to dispatch, and the second to land takes the other's file when it merges main
raise: crate runtime +82, tests +58, comments +2
---
A notebook cell can no longer read or stop another session's background jobs. The kernel's `bash()` helper polls, tails, kills and releases jobs by number, and the numbers count up across every session in the process, so a child could read its parent's and siblings' job output, or kill their jobs, by guessing ids. Each kernel now answers only for jobs it started itself; any other number reads as "no such job", the same answer a number that never existed gets. The host-request registry moved from `kernel.rs` into `kernel/registry.rs`, at the same path for its users, since `kernel.rs` was at its size limit.
