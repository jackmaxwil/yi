---
issue: Closes #2570
raise: crate kernel +92, tests +117, comments +5
cut: none crates/kernel/src/client.rs
---
A kernel that dies under a running cell now fails that cell with its stderr, `Kernel exited unexpectedly. stderr tail:` and the exit line, where it said only `Kernel has been shut down`. Faulthandler is armed at boot on the stderr copy ipykernel saved, because ipykernel points fd 2 at a pipe its own thread reads, so a dump written there died with the process. A crash dump is shown from its first line, the frame that died; other stderr by its last 4,096 characters, and either cut says so in a `[…]` row.
