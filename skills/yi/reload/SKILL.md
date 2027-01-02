---
name: reload
description: >
  Hot-reload the running session onto the newly installed yi binary with one
  `reload` call, without the user typing /reload. Use after a global install or
  when the running server is stale. Do NOT use for config, skill or prompt
  reloads that do not change the binary.
covers: tool:reload
match_phrases: |
  ask: reload yi | hot reload | reload the session | reload binary
  ask: reload onto new binary | pick up new binary | use the new binary
  ask: running old binary | binary is stale | stale server
  ask: still on old version | restart onto new version
  ask: load installed version | after yi update | move session to new build
  ask: switch to new yi build
near_miss: |
  Which version is the server running?
  Which session is this?
  What version is this binary?
  Load the CSV into a table.
  Fix the import in src/reload.rs.
---

# reload

Call `reload` once after a new `yi` binary is installed globally. The tool asks the daemon to
upgrade the running server onto the installed binary, so it works from a lane worktree as well as
the repository root.

Bare `/reload` affects every session. A busy turn finishes normally. The server carries unread
input into the next worker. Leave sessions alone while it switches.

If a kernel cannot save all its variables, keep the current process. Only the person at the
terminal can authorize dropping those variables with `/reload --accept-kernel-loss`.

Reload waits for running turns and kernel cells to finish. It never interrupts them.
`--accept-kernel-loss` only consents to losing kernel values, not to stopping active work.

A reload does end the programs in terminals a person opened through the daemon (Desktop, a phone):
ask first when one may be open. The server's own move onto a new install waits for those, and a
session's box holds that move too, until the box or its session is closed; `--accept-kernel-loss`
lets it go. A console waits for its shells and browser panes before it restarts itself.
