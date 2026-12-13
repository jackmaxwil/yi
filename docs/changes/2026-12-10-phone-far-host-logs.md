---
issue: Closes #2841
growth: +940 the three addresses are the whole host side (a log reader with a tail cap, a page cap and whole-character pages, a docker row list and a launchctl row list, each cut by one shared function); a tool per address, or a poll of `bash` from the phone, was weighed and lost, since a phone has neither a shell nor a disk of the host's, and deleting the bounds would be silent caps
shares: #2924 it moves `desktop/crates/phone/src/far.rs` to `start/far.rs` and edits `start.rs`; whichever lands second merges main and carries the edits
raise: crate runtime +918, crate tools +22, tests +556, comments +39
decision: the host's worker log, containers and Yi services are three addresses of the one resolver, `log://worker`, `docker://containers` and `service://yi`, served to a paired client's `_yi/read` alone (the model's own `read` of them is refused), each bounded and saying so in a `[…]` row | the owner's house rule that a new source of context is a scheme on the one resolver, not a tool, and #2841: a phone has no disk or docker of the host's to read, and Desktop's Logs, Containers and Daemons panes read this Mac | drop the three arms in `fetch/host.rs`; Desktop keeps reading its own disk and docker
ledger+: ACP v2 server | `log://worker` reads the daemon's worker log, its last 64 KiB under a `log worker · <file> · <N> bytes` header or paged by byte at most 1 MiB a read, `docker://containers` lists up to 500 rows of `docker ps -a` and `service://yi` up to 200 `launchctl list` rows of Yi's services; each cut says kept of total, its cap and the call that gets the rest, and a host with no docker or launchctl answers one `[…]` row saying so (`acp_protocol::a_far_client_reads_the_hosts_worker_log_by_address`, T1)
---
Joined to a far host, the phone's Logs, Containers and Daemons panes show the host's, named by the
host's name, and read it only while a pane of the kind is open. The three addresses are a paired
client's alone: the model's own `read` of them is refused (`served to a paired client only`).

- The host serves three addresses, read with `_yi/read` of a paired client. `log://worker` is
  `~/.yi/daemon.worker.log`: unpaged, its last 65,536 bytes, whole lines, under
  `log worker · <file> · <N> bytes` and, when cut, a row naming kept of total and
  `unpaged log cap 65536 bytes`; with an `offset` it pages by byte (1-based, at most 1,048,576 a
  read, a page never ends inside a character), so a client follows the file by the size it was
  told. `docker://containers` is `docker ps -a` as one JSON row each (id, name, image,
  state, status, ports, no labels), and `service://yi` is `launchctl list` kept to labels starting
  `com.yi.` or `yi.`; each list is at most 500 and 200 rows and 51,200 bytes. A cut ends
  `[… 500 of 501 containers listed · MAX_CONTAINERS 500 · …]` or names `LIST_BYTES 51200 bytes`; a host with no docker, a docker
  that does not answer, or no launchctl answers one `[…]` row that says so. The log reads through
  the read gate and the wall as a file does and pages by byte; an offset past a log that became
  shorter answers `[… log restarted …]`, and a page larger than 1 MiB says which cap cut it.
- `yi-phone::far::host` holds the three sources. Each reads the host while a window shows a pane
  of its kind (`SourceCmd::Seen`, from the phone's settle): the log every 2 s from the byte it
  ended at, holding an unfinished line for its rest; containers every 5 s through `yd-sources`'s
  own `docker::read`; services every 10 s. A source with no pane reads nothing, on a timer or on a
  refresh.
- A panel says whose it is: the host's name replaces `docker` and `This Mac` in the header chips
  and the Login legend, and is the `source` of every log line. A feed with nothing to show, or a
  cut, carries one `far:note` row that no list shows as a row; the pane puts its `say` under the
  header, and with no rows it leads with "Nothing to show yet:" and the host's reason.
- A docker not on the daemon's PATH is looked for at Docker Desktop's and Homebrew's fixed paths
  before the host says it is missing, and a host with no `launchctl` says a Mac has it. A failed
  read forgets the rows last sent, so the same good answer makes the pane live again. A log page's
  text is as long as the bytes it came from (an invalid byte is `?`), so a client's place in the
  file stays the byte the host read to.
- Not built: CPU and memory for containers (`docker stats` has no address), a service's log, and
  any action on a container or service; a far client only reads.
