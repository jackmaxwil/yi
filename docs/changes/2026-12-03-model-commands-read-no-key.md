---
version: 0.1275.0
issue: Refs #2546
raise: crate cli +5, tests +67, comments +2
shares: #2594 both edit docs/YI_DESIGN.md; this one changes only the §18.3 rustix row
---
On Linux a command the model runs can no longer read the provider key out of the `yi` process that started it. Yi already removes provider keys from every child's environment, but the parent kept them, and any process of the same user could read them from `/proc/<yi>/environ` or `/proc/<yi>/mem`. That includes the fixer bot, whose `yi ask --yolo` runs commands with no sandbox and with `OPENROUTER_API_KEY` set. `yi` now marks itself non-dumpable (`PR_SET_DUMPABLE` 0) as its first act, so those files belong to root until an exec. The kernel resets the flag at every exec of a non-setuid program, so commands, the Python kernel and MCP servers start dumpable as before. What the flag costs is a core file from `yi` and a debugger attaching to it without root.

Contained sessions were already closed on both platforms: Landlock refuses a sandboxed process access to a process outside its domain, and Seatbelt's `process-info` rule covers only the same sandbox. On macOS an uncontained (`--yolo`) command still reads the key with `ps eww`, because macOS has no process attribute that hides a process's environment from its own user. Closing that needs the key handed to Yi some way other than the environment, which this change does not do.
