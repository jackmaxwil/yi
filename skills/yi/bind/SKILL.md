---
name: bind
description: >
  Bind a checkout to the machine its sessions live on with `yi bind`; read it with --show.
  Use when bare `yi` refuses a checkout bound elsewhere, or two clones should share sessions.
match_phrases: |
  ask: yi bind | bind checkout | bind the checkout | bind this repo
  ask: bind repo to host | unbind checkout | bound elsewhere
  ask: checkout bound to another machine | yi refuses checkout
  ask: share sessions between clones | two clones share sessions
  ask: move sessions home | change checkout home
  ask: which machine is checkout bound | bind show | bind local
near_miss: |
  Bind this key to the picker.
  The socket bind failed with permission denied.
  Print and bind the report.
  Clone the repo into my home folder.
---

Usage: `yi bind [HOST|local] [WORKSPACE-ID]`, `yi bind --show`. Output is plain lines: the checkout path, its workspace id, and the home it now has.

- A workspace id is 32 lowercase hex characters, minted at the first bind and kept in the checkout: `git config --local yi.workspace`, or `.yi/workspace` outside git. Linked worktrees (lanes) share their checkout's id.
- `~/.yi/bindings.json` on this machine maps each id to its home: `local` or a host name. `~/.yi/workspaces.json` maps each id this machine is home to onto its checkout path.
- Bare `yi` joins the binding's home over ssh and opens in the home's own checkout; an unbound checkout opens on this machine's daemon, and `--socket` names a daemon outright. A home that cannot be reached refuses ("HOST is not reachable (…), and nothing was started here") and never opens locally; `yi --on local` does.
- `yi --on HOST` in an unbound checkout asks once when HOST holds a checkout with the same `origin` ("HOST has a checkout of this repository at PATH … Bind this checkout to it?"). A no binds it `local`, so it is never asked again. With `--cwd PATH` on the host it asks "Bind this checkout to PATH on HOST?" and a yes records the id on both machines.
- "a daemon older than this yi has no _yi/workspaces" means the host's yi predates bindings: `ssh HOST yi update`.
- Two clones are two workspaces. To make them one, take the id `yi bind --show` prints in the first and run `yi bind <home> <id>` in the second; it says which id it replaced.
- Never edit `yi.workspace` by hand: an id that is not 32 hex characters reads as unbound.
