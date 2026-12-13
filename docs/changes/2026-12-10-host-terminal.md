---
issue: Closes #2842
decision: a paired device may run a shell on the host: a client attached to a session, a paired device or one on the host's own socket, opens the person's own login shell in that session's folder with `_yi/pty_open`, outside the agent's sandbox and out of the agent's reach, and every client attached to the session shares its shell of one name | the owner wants every panel on the phone, a phone cannot run `ssh -t`, and a shell started on the laptop should be picked up on the phone; what bounds a paired device is the pairing: a pinned key the host admitted by a typed code, and `yi daemon unpair`, which cuts that device's connections and leaves the shared shells to the clients still using them; a client with no origin record is refused, a session holds four shells and the host thirty-two, and a session's end or the daemon's stop kills every process of a shell's session | delete `crates/acp/src/daemon/pty.rs` and its one dispatch line; no stored shape depends on it
growth: +1200 the daemon's terminal (pty.rs: the PTY pair, the ring and its sender, the gate, the four verbs, the two caps, the wait that sees a shell leave, the walk of the process list that ends a shell's whole session, base64 in), three wire shapes and their method names; weighed for deletion: hosting it in the worker as the plan drew it (refused, only the daemon knows a client's origin and attachment, and a worker swap would take the shell), a base64 decoder crate (refused, twenty-five lines against a new edge in yi-acp; the encoder is yi-types' own), separate params per verb (one shape serves the four), a shell per device with its own cap and an end at unpairing (built in review, then cut by the owner: a shell is shared), and #2801's client-side "off when far" notices, which are not on main to delete
raise: crate acp +1129, crate cli +7, crate types +72, tests +669, comments +87
shares: #2865 its stack (#2822, #2817) is merged into this branch; the merge resolves that stack against main in daemon.rs, commands.rs, host.rs, config.rs, settings.rs, the completions and cli.md, and the daemon's terminal is one dispatch line beside its `_yi/unpair` route
shares: #2822 it stands on #2817 and carries the same relay and pairing files
shares: #2817 main and its branch each added a `hosts` row to crates/types/src/settings.json and docs/reference/config.md and a `daemon` verb; this branch keeps one of each, which #2817 owes when it merges main
shares: #2928 both add a far source to the phone's far.rs and start it in start.rs; this one appends the terminal source, its tests in a module of their own, and one row in the wire fixtures' README
shares: #2924 it reworks the far Files and Changes sources; the terminal source, `Asker::hear` and the one `mod` line in crates/acp/src/lib.rs's neighbour are apart from its hunks
cut: none crates/acp/src/daemon/client.rs
ledger+: daemon (ACP-router supervisor + worker/root) | a client attached to a session, a paired device or one on the host's own socket, runs the person's shell on the host in that session's folder (`_yi/pty_open`, `_yi/pty_input`, `_yi/pty_resize`, `_yi/pty_close`, output as `_yi/pty` frames counted in bytes); every attached client shares the session's shell of one name; a dropped link leaves it running and the next open reads on from a 256 KiB ring, a gap said; an unpaired device loses its access and the shell stays; a session's end, its worker's exit or the daemon's stop kills every process of the shell's session (`serve_pty::a_command_sent_to_a_terminal_runs_in_the_sessions_folder_on_the_host`, `serve_pty::a_dropped_link_leaves_the_shell_running_and_the_next_attach_resumes_its_output`, `serve_pty::a_connection_not_attached_to_a_session_is_refused_a_terminal_on_it`, `serve_pty::a_devices_shell_is_picked_up_on_the_hosts_socket_and_outlives_the_devices_unpairing`, `serve_pty::a_stopped_daemon_leaves_no_shell_behind`)
---
A paired device runs a shell on the host. This is a new power, stated plainly: a client attached
to a session may open the person's own login shell on the host, in that session's folder, as the
person, outside the agent's sandbox. It is not a tool: the agent has no call that opens, reads or
types into it. For a paired device what bounds it is the pairing, not attachment: any paired device
can attach to a session by resuming it.

- The daemon holds the PTY, not the worker: `_yi/pty_open {sessionId, terminalId?, cols, rows,
  after?}` answers `{terminalId, seq, started?}`; `_yi/pty_input {sessionId, terminalId, data}`
  carries keys as base64, `_yi/pty_resize` a new size, `_yi/pty_close` hangs it up. Output arrives
  as `_yi/pty {sessionId, terminalId, seq, data, gap?, ended?}`, `seq` the count of bytes the
  shell wrote before `data`.
- A shell is shared. It is named by its session and its `terminalId`, and every client attached
  to the session reaches the one shell of that name: a shell started on the laptop is picked up
  on the phone, and both read it and type into it. Its window is the size whichever client last
  asked for with `_yi/pty_resize`; an open that finds the shell running leaves its size alone, so
  a client that only comes back to read resizes nothing.
- A paired device and a client on the host's own socket (a Mac over ssh) may both use the verbs.
  A client with no origin record is refused (-32002), and one not attached to the session is told
  to resume it first. The verbs attach nobody.
- `yi daemon unpair <name>` cuts that device's connections, and so its access. The shells stay:
  another client may be using them.
- A session holds four shells and the host thirty-two; one more is refused by the cap's name
  and number, naming `_yi/pty_close`.
- The host keeps a shell's last 256 KiB. A link that drops leaves the shell running; opening the
  same `terminalId` again with `after` reads on from that byte, and bytes that fell out of the ring
  are counted in `gap`. A client with sixteen frames unread is sent no more until it reads.
- A shell is never replaced behind the person. An open that reads on (`after`) starts none: when
  the host no longer runs that shell it is refused, "terminal "tab-1" has ended on the host; open
  it without `after` to start a new shell". The same refusal answers an `after` past the end of
  the shell now under that name, which is another shell. A plain open that starts one says
  `started: true`. So a shell that died with its worker is not put back by a phone's own timer.
- A shell that leaves by itself (`exit`) is reaped at once: its end is sent after its last output,
  and its place, its threads and its sender are freed without waiting for a close.
- A shell ends with its session (`session/close`, `session/delete`, its worker's exit, or the
  daemon dropping a session entry no client confirmed) and with the daemon (a stop, or an upgrade
  that hands the socket on).
  Ending it hangs up every process whose session is the shell's, waits 300 ms, then kills them:
  the shell, its job in front and its jobs behind (`&`, `nohup`), whether or not they ignore a
  hangup. The list is `/proc` on Linux and `ps` on macOS, read by session id. Only a process that
  started a session of its own (`setsid`, a daemon) is no longer the shell's and is left, as
  under sshd. A daemon killed outright runs none of this; the kernel then hangs up the foreground
  job alone.
- The daemon opens the PTY without taking it as its own terminal. Recording the fixture found
  that a daemon which leads its session (one a service manager starts) took the PTY by opening
  it, and the shell then failed with "yi __pty: Operation not permitted (os error 1)".
- A window size or any other param the verb cannot read is refused for what it is:
  "_yi/pty_resize cannot read its params: invalid type: string "wide", expected u16".
- On the phone, a terminal tab joined to a far host is that host's shell: `yi-phone::start::far::terminal`
  answers the terminal feed's asks by calling the host, draws the frames into the tab's own
  screen, and names the shell `tab-<n>`, so the same tab on another device joined to the session
  is the same shell. It opens again every five seconds to read on, since a new
  connection is sent a shell's output only once it asks. Lost output is drawn as a row: "[… 41
  bytes of output were not kept: the host keeps a terminal's last 256 KiB for a client that is
  away or slow]"; output this client itself let go, past the 256 frames it holds unread, is said
  as its own: "[… 40 bytes of output were dropped here: this client fell more than 256 frames
  behind the host, the most it holds unread]". An attach that reads on names no size, and one
  answered from a byte before those drawn is another shell. When the shell has ended the tab says "[the shell ended on the host; press a key
  for a new one]" and starts nothing; the next key starts one, drawn under "[the shell ended; this
  is a new one]", and that key is not typed into it. A hand-off tab's command is not typed for the
  person on a far host yet: the tab opens a plain shell.
- Desktop's wire client hands a notification to a source that asked to hear its method
  (`Asker::hear`), beside the answers it already pairs with their calls.
- A `~/.yi/paired.json` the host cannot read or parse is an error, never an empty list: a new
  pairing is refused with the file's path, the parse error and "mend or remove it on the host",
  said on both sides, and the file is left as it is. It used to read as empty, so the next
  pairing rewrote it with one device and locked out every device paired before.
- A client held back for sixteen unread frames costs its shell no copy of the output: the queue
  is checked before a frame is built, under the lock the shell's reader takes.

This branch carries #2865's stack (#2822, #2817), merged here against main: `yi daemon pair`,
`unpair <name>` and a `status` with no machine go to the pairing handler and the rest to main's,
one `hosts` row is kept, and `HostConfig` holds `hostKey` and `remoteUser` beside `noiseKey`. Part
of the raise above prices that merge's own lines. The terminal journeys reach the daemon as a
paired device through `crates/cli/tests/host_pair.rs`'s relay harness, opened to them here.
