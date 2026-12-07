---
version: 0.1285.0
decisions: D770
issue: Closes #2646
raise: crate runtime +16, crate kernel +73, tests +138, comments +7
cut: none crates/kernel/src/snapshot.rs
decision: a root-role child prewarms its kernel once its store attaches, as the root does; a reader, worker or supervisor still boots on first use | a root child is a full agent whose first Python call otherwise waits out a whole kernel boot, and the root already holds a kernel per session on the same premise; readers and workers rarely run Python | set the child's `kernel_prewarm` back to false in `child_factory`
---
Python cells are faster. A session's kernel prewarm starts once its session store attaches, not
while the runtime is wired: under the daemon the prewarm used to run first, boot with no
snapshot, and the first cell then disposed that kernel and booted a second, paying the whole
boot on the model's first Python call. A root-role child now prewarms its kernel too; readers,
workers and supervisors still boot on first use. A user cell's variable names now come back in
its own `execute_reply` as a user expression, so no listing cell follows each call (a failed
cell still gets one listing); the listing cell and the expression share one filter. `!cmd`
lines run on a pty of their own instead of ipykernel's pexpect reader: output still streams
line by line, the command runs in its own session with no controlling terminal, and the read
ends when the shell exits even if a background child holds the pty. `x = !cmd` is unchanged.
