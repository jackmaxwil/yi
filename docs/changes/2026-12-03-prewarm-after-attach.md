---
raise: crate runtime +18, crate kernel +81, tests +119, comments +6
shares: #2624 disjoint hunks in kernel.rs and wiring.rs: this branch edits the prewarm call and the kernel_prewarm doc, #2624 job_profile and the sandbox helpers
shares: #2609 disjoint hunks in kernel.rs: this branch edits the post-cell name listing, #2609 execute_user_cell
---
Python cells are faster. A session's kernel prewarm starts once its session store attaches, not
while the runtime is wired: under the daemon the prewarm used to run first, boot with no
snapshot, and the first cell then disposed that kernel and booted a second, paying the whole
boot (about 0.4 s warm) on the model's first Python call. A root-role child now prewarms its
kernel too; readers, workers and supervisors still boot on first use. A user cell's variable
names now come back in its own `execute_reply` as a user expression, so no listing cell follows
each call (a failed cell still gets one listing). `!cmd` lines run as a plain subprocess instead
of ipykernel's pty reader, about 19 ms a line instead of 138; output is one merged stream as
before, and `x = !cmd` is unchanged.
