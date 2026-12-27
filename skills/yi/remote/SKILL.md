---
name: remote
description: >
  Join a daemon on another machine: `yi --on HOST` runs the console over `ssh HOST yi attach`.
  Use when the user wants their sessions to run on a remote host.
match_phrases: |
  ask: yi on host | yi --on host | run on remote host | run sessions on remote
  ask: join remote daemon | attach to remote | attach over ssh | yi attach
  ask: connect to remote yi | connect to daemon on | use yi on server
  ask: console over ssh | remote sessions | remote machine sessions
  ask: work on remote machine | ssh into yi | open yi on the server
near_miss: |
  Add a git remote for the mirror.
  The TV remote needs batteries.
  Is this a remote job?
  Fetch from the remote and rebase.
---

Usage: `yi --on <host> [--cwd <the checkout's path on host>]` (or `yi console --on …`); `yi attach`
on the host is what ssh runs, and prints nothing of its own: its stdout is the daemon's ACP lines.

- `<host>` is an ssh destination, so a `Host` alias in `~/.ssh/config` works; `local` is this
  machine's daemon. The host needs `yi` on its PATH or in `~/.local/bin`; `yi attach` there starts
  that host's daemon if none answers.
- ssh runs with `BatchMode=yes`: no password or host-key prompt can appear inside the console. Log
  in once from a terminal (`ssh <host> true`) so the key is known and an agent or key file answers.
- One connection per host is kept open for ten minutes (`~/.yi/ssh/`), so a reconnect is a new
  channel, not a new handshake; a HOME too long for ssh's 104-byte socket path dials afresh each
  time. A dead link is noticed within 45 s (`ServerAliveInterval=15`, three misses); the console
  then redials and resumes each session from the last entry it saw, and sends again, under the
  same request id, any prompt the daemon had not answered.
- The status line names why a link ended: ssh's exit and its last stderr line, such as
  `ssh: connect to host forge port 22: Connection refused (link exit status: 255)`.
- A host ssh reaches at a Tailscale address (after `~/.ssh/config`, read with `ssh -G`) is a
  tailnet peer: ssh trusts the host keys `tailscale status` lists for it, with no prompt, and one
  `ssh <host> true` runs first, bounded at 15 s. A Tailscale check then prints its approval address
  and `yi` exits: open it, approve, rerun. A policy refusal, a stopped or logged-out Tailscale, an
  offline peer or an expired key exits with ssh's words and one line on what to run. While the link
  is up the status line names its path: `forge · direct`, `forge · relay (lax)` or `peer relay`.
- The host's own `~/.yi/workspaces.json` names its checkout of this workspace, so `--cwd` is needed
  only the first time: then the path is the host's, and a yes to "Bind this checkout to PATH on
  HOST?" records it on both machines (the `bind` skill). The solo TUI and other verbs refuse `--on`.
- A client that shares no disk with the host reads through the worker, never a path of its own:
  `_yi/read {sessionId, address, offset?, limit?}` answers `{text, next?}` for any address the
  model's `read` takes (`local://src/lib.rs`; `local://.` lists the workspace, folders first with a
  `/`) under that session's wall and the same permission decision as the model's `read`, which never asks a far client: a read that would ask is refused, naming why. Past 51,200 bytes the text ends in the
  model's `[…]` cut row, and `next` is the `offset` that reads on.
- A client with no browser of its own on the host (a paired phone, or a Mac joined over ssh)
  watches and drives a browser page that lives on the host: `_yi/page_open {sessionId, page, url | html, width?, height?, scale?, phone?}` starts it under
  the device's own number `page`; `_yi/page` notifications then carry `{seq, data}` (one frame in
  base64, a PNG, or a JPEG for a photograph page opened with `"jpeg": true`: read its first bytes), `{url}`, `{note}` or `{closed}`. Answer each frame with
  `_yi/page_input {sessionId, page, seen: seq}`: the host sends the next frame only once the frame
  it sent is seen, and keeps only the newest meanwhile (`dropped` counts the ones replaced), so
  nothing queues on a slow link. Input rides the same verb as `input`: `{kind: "tap", x, y}`,
  `scroll {x, y, dx, dy}`, `key {key}`, `text {text}`, `go {url}`, `back`, `forward`, `reload`,
  `size {width, height, scale}`, and Design's question, `ask {id, args}`: `{op: "at", x, y}` picks the
  element there, `{op: "set", p, v, a, b}` changes one of its styles on the page alone, `{op:
  "reset"}` puts every change back, `{op: "field"}` says whether a text field has the keyboard, and `{answer: {id, result | error}}` comes back in a
  notification. Sizes are the page's own points: a page at rest is sent once more at `scale` pixels
  a point, and `phone: true` tells sites they are on an iPhone. A page is its device's by paired name: after a reconnect the same
  `page` number is the same page, and opening it again reuses it. While a page is on screen send
  `_yi/page_input` at least every few minutes (the phone sends one every 20 s, naming the last
  frame drawn): a page not heard from in ten minutes closes, one whose device disconnected closes
  after a minute, and an unpaired device's or a closed session's closes at once.
  Refusals to act on: "Permission denied: Denied by the reviewer wall … deny_url" (the
  session's wall covers the address; a page that wanders behind it closes with the same words),
  a `{note}` "blocked N requests to addresses this session may not reach" (the wall also judges
  every frame, picture, fetch and redirect a page makes; a websocket is not checked),
  "no open page N" (it closed: open it again), "this client has 2 host pages open (DEVICE_PAGES 2)" and
  "4 host pages are open in this worker process (MAX_PAGES 4)" (close one with `_yi/page_close`).
- A client attached to a session, a paired device or one on the host's own socket, may run the
  person's own shell on the host, in that session's folder: `_yi/pty_open {sessionId,
  terminalId?, cols, rows, after?}` answers `{terminalId, seq, started?}`, then `_yi/pty_input
  {sessionId, terminalId, data}` (base64), `_yi/pty_resize` and `_yi/pty_close`; output arrives as
  `_yi/pty {sessionId, terminalId, seq, data, gap?, ended?}`, `seq` counting the shell's bytes. It
  is the person's shell, outside the sandbox, and no tool: the agent cannot open, read or type
  into it. A shell is shared: every client attached to the session that names the same
  `terminalId` reads and types into the one shell, sized by the last `_yi/pty_resize` (an open that finds it
  running resizes nothing). A dropped link
  leaves it running; open again with the same `terminalId` and `after` to read on, and a `gap`
  says how many bytes fell out of the 256 KiB the host keeps. An open with `after` never starts a
  shell: if that one has ended, or `after` is past its end, it is refused, and a plain open starts another and says `started`.
  Refused too: a client not attached to the session (resume it first), and one more shell than 4
  a session or 32 on the host (close one). Closing or deleting the session, its worker exiting or
  stopping the daemon ends the shells and every job they started; `yi daemon unpair <device>` cuts
  that device off and leaves them running.
