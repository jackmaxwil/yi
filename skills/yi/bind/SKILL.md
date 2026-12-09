---
name: bind
description: >
  Bind a checkout to the machine its sessions live on with `yi bind`; read it with --show.
  Use when bare `yi` refuses a checkout bound elsewhere, or two clones should share sessions.
---

Usage: `yi bind [HOST|local] [WORKSPACE-ID]`, `yi bind --show`. Output is plain lines: the checkout path, its workspace id, and the home it now has.

- A workspace id is 32 lowercase hex characters, minted at the first bind and kept in the checkout: `git config --local yi.workspace`, or `.yi/workspace` outside git. Linked worktrees (lanes) share their checkout's id.
- `~/.yi/bindings.json` on this machine maps each id to its home: `local` or a host name. `~/.yi/workspaces.json` maps each id this machine is home to onto its checkout path.
- Bare `yi` joins the binding's home. An unbound checkout opens on this machine's daemon. A checkout bound to another host refuses with "this checkout's home is HOST": this build cannot join another machine yet, so `yi bind local` is the way to work here, and `--socket` names a daemon outright.
- Two clones are two workspaces. To make them one, take the id `yi bind --show` prints in the first and run `yi bind <home> <id>` in the second; it says which id it replaced.
- Never edit `yi.workspace` by hand: an id that is not 32 hex characters reads as unbound.
