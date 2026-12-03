---
version: 0.1244.0
issue: Closes #2570
raise: crate kernel +71, tests +234, comments +8
cut: none crates/kernel/src/client.rs
---
A kernel that dies under a running cell now fails that cell with its stderr, `Kernel exited unexpectedly. stderr tail:` and the exit line, where it said only `Kernel has been shut down`. Faulthandler is armed at boot on the stderr copy ipykernel saved, because ipykernel points fd 2 at a pipe its own thread reads, so a dump written there died with the process. The kernel reads shut down, and its cell is taken by the exit watcher, before stderr is drained, so the runtime's death check never sees a live kernel and no IOPub failure answers the cell first. A crash dump is shown from its first line, the frame that died; other stderr by its last 4,096 characters; the stored 16,384 bytes count what they dropped, so each `[…]` row gives the true total and both caps.
