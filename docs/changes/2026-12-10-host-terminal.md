---
issue: Closes #2842
decision: a paired device may run a shell on the host: a client attached to a session opens the person's own login shell in that session's folder with `_yi/pty_open`, outside the agent's sandbox and out of the agent's reach | the owner wants every panel on the phone and a phone cannot run `ssh -t`; what bounds it is the pairing (a pinned key the host admitted by a typed code), `yi daemon unpair`, that a client with no origin record or not attached to the session is refused, four shells a session, and that a session's end or the daemon's stop kills its shells | delete `crates/acp/src/daemon/pty.rs` and its one dispatch line; no stored shape depends on it
growth: +853 the daemon's terminal (pty.rs: the PTY pair, the ring and its sender, the gate, the four verbs, the hangup and kill, base64 both ways), three wire shapes and their method names; weighed for deletion: hosting it in the worker as the plan drew it (refused, only the daemon knows a client's origin and attachment, and a worker swap would take the shell), a base64 crate (refused, forty lines against a new edge in yi-acp), separate params per verb (one shape serves the four), and #2801's client-side "off when far" notices, which are not on main to delete
raise: crate acp +795, crate cli +7, crate types +62, tests +448, comments +54
shares: #2865 its stack (#2822, #2817) is merged into this branch; the merge resolves that stack against main in daemon.rs, commands.rs, host.rs, config.rs, settings.rs, the completions and cli.md, and the daemon's terminal is one dispatch line beside its `_yi/unpair` route
shares: #2822 it stands on #2817 and carries the same relay and pairing files
shares: #2817 main and its branch each added a `hosts` row to crates/types/src/settings.json and docs/reference/config.md and a `daemon` verb; this branch keeps one of each, which #2817 owes when it merges main
shares: #2928 both add a far source to the phone's far.rs and start it in start.rs; this one appends the terminal source, its tests in a module of their own, and one row in the wire fixtures' README
shares: #2924 it reworks the far Files and Changes sources; the terminal source, `Asker::hear` and the one `mod` line in crates/acp/src/lib.rs's neighbour are apart from its hunks
cut: none crates/acp/src/daemon/client.rs
ledger+: daemon (ACP-router supervisor + worker/root) | a client attached to a session runs the person's shell on the host in that session's folder (`_yi/pty_open`, `_yi/pty_input`, `_yi/pty_resize`, `_yi/pty_close`, output as `_yi/pty` frames counted in bytes); a dropped link leaves it running and the next open reads on from a 256 KiB ring, a gap said; a client not attached is refused; a session's end, its worker's exit or the daemon's stop kills the shell and its foreground job (`serve_pty::a_command_sent_to_a_terminal_runs_in_the_sessions_folder_on_the_host`, `serve_pty::a_dropped_link_leaves_the_shell_running_and_the_next_attach_resumes_its_output`, `serve_pty::a_client_not_attached_to_a_session_is_refused_a_terminal_on_it`, `serve_pty::a_stopped_daemon_leaves_no_shell_behind`)
---
A paired device runs a shell on the host. This is a new power, stated plainly: a client attached to
a session may open the person's own login shell on the host, in that session's folder, as the
person, outside the agent's sandbox. It is not a tool: the agent has no call that opens, reads or
types into it.

- The daemon holds the PTY, not the worker: `_yi/pty_open {sessionId, terminalId?, cols, rows,
  after?}` answers `{terminalId, seq}`; `_yi/pty_input {sessionId, terminalId, data}` carries keys
  as base64, `_yi/pty_resize` a new size, `_yi/pty_close` hangs it up. Output arrives as
  `_yi/pty {sessionId, terminalId, seq, data, gap?, ended?}`, `seq` the count of bytes the shell
  wrote before `data`.
- Every verb is refused (-32002, "a terminal runs only on a session this client is attached to
  ... resume the session first") for a client the daemon has no origin record for, and for one not
  attached to the session. The verbs attach nobody. A session holds four shells; the fifth is
  refused by that number, naming `_yi/pty_close`.
- The host keeps a shell's last 256 KiB. A link that drops leaves the shell running; opening the
  same `terminalId` again sends what was kept from `after` on, and bytes that fell out of the ring
  are counted in `gap`. A client with sixteen frames unread is sent no more until it reads, so a
  flood costs a slow client a gap and not its connection.
- A shell ends with its session (`session/close`, `session/delete`, or its worker's exit) and with
  the daemon (a stop, or an upgrade that hands the socket on). Ending it hangs up the shell's
  process group and the terminal's foreground job, waits 300 ms, then kills both: a command that
  ignores its hangup does not outlive it. A job that left the shell's session on purpose (`setsid`,
  a `nohup` in the background) is not found, as under sshd. A daemon killed outright runs none of
  this; the kernel then hangs up the foreground job alone.
- The daemon opens the PTY without taking it as its own terminal. Recording the fixture found
  that a daemon which leads its session (one a service manager starts) took the PTY by opening
  it, and the shell then failed with "yi __pty: Operation not permitted (os error 1)".
- On the phone, a terminal tab joined to a far host is that host's shell: `yi-phone::far::terminal`
  answers the terminal feed's asks by calling the host, draws the frames into the tab's own
  screen, and names the shell `tab-<n>`, so the same tab finds its shell again after a drop or a
  relaunch. It opens again every five seconds, since a new connection is sent a shell's output
  only once it asks. Lost output is drawn as a row: "[… 41 bytes of output were not kept: the host
  keeps a terminal's last 256 KiB for a client that is away or slow]". A hand-off tab's command
  is not typed for the person on a far host yet: the tab opens a plain shell.
- Desktop's wire client hands a notification to a source that asked to hear its method
  (`Asker::hear`), beside the answers it already pairs with their calls.

This branch carries #2865's stack (#2822, #2817), merged here against main: `yi daemon pair`,
`unpair <name>` and a `status` with no machine go to the pairing handler and the rest to main's,
one `hosts` row is kept, and `HostConfig` holds `hostKey` and `remoteUser` beside `noiseKey`. Part
of the raise above prices that merge's own lines.
