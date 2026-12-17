---
name: reload
description: >
  Hot-reload the running session onto the newly installed yi binary with one
  `reload` call, without the user typing /reload. Use after a global install or
  when the running server is stale. Do NOT use for config, skill or prompt
  reloads that do not change the binary.
covers: tool:reload
---

# reload

Call `reload` once after a new `yi` binary is installed globally. The tool asks the daemon to
upgrade the running server onto the installed binary, so it works from a lane worktree as well as
the repository root.

The daemon answers immediately with the blockers still busy (usually this turn), then performs the
swap when the session is idle and resumes it from the ledger. Finish the answer normally; do not
ask the user to type `/reload`.

If answers keep reporting a missing root worker or a stale binary, run the same action with the
daemon's `_yi/worker_replace` request and `acceptKernelLoss`, or check `yi --version` against the
installed version.
