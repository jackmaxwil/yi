---
version: 0.1678.0
decisions: D1017, D1018, D1019, D1020, D1021, D1022
issue: #3347
decision: a daemon ends by itself after 10 minutes with no client, no worker and nothing owed, unless a service runs it, a person started it in a terminal, a device is paired with it or it waits at a relay; with a paired device only its workers go (amends D602) | a console leaves its daemon running on purpose, and nothing ever ended it, so each test home, lane and old socket kept one for good | return false from `over` in `crates/acp/src/daemon/idle.rs`
decision: a worker ends after the 10 minutes an idle kernel keeps (D878) when it owes nothing, and its sessions stay listed with their terminals; an idle kernel that cannot be saved keeps its worker and its daemon | a worker per folder stayed for as long as the daemon did, and a second setting for the same wait would only differ by mistake | drop `ask_idle` from the daemon's loop
decision: what is owed is one table with a column for a session's unload, an automatic upgrade and a worker's end, and whatever cannot be told counts | two lists answered the same question and had grown apart: a commit or a clock job held one and not the other | split `owes.rs` again
decision: an idle session's box is stopped, not removed, and counts as owed for an automatic upgrade and for a worker's and a daemon's end; only a close, a delete or an asked stop removes it | a box's files have no other copy, and the process that started it removes it as it ends | take `Box` out of the two columns
decision: whoever mails a request to a stopped session starts the daemon when none answers, unless a person stopped it | only a daemon reads the mail of a stopped session, and it may have ended since | drop `mail_starts_daemon`
decision: under a service the first process stays once another daemon serves, and exits 1 when none has answered for 30 s; launchd restarts it only after a failure | an upgrade ends the process launchd watches, and launchd then started one every 10 s for good beside the daemon that served; systemd saw a clean end and restarted nothing | write `KeepAlive` true again and exit at a handover
ledger~: daemon (ACP-router supervisor + worker/root) | one worker per root, ACP v2 on both hops, | one daemon per socket by a lock, so a client that comes while one ends gets the next (`serve_signals::a_client_that_comes_while_a_daemon_ends_gets_the_next_one`, T2); workers end after 10 idle minutes and the daemon after them, each when it owes nothing (`serve_signals::idle_workers_end_then_the_daemon_and_what_runs_is_kept`, `serve_signals::a_job_due_tomorrow_keeps_the_daemon`, T2), and a mailed request starts it again (`serve_signals::a_request_to_a_stopped_session_starts_a_daemon`, T2); one worker per root, ACP v2 on both hops,
ledger~: daemon on another host | starts it as a user service, | starts it as a user service, whose first process stays for the daemon after an upgrade (`serve_signals::the_process_a_service_started_stays_for_the_daemon_after_it`, T2), and
ledger~: kill and ps | each row printing the command that stops it, with `--json`; | each row printing the command that stops it and what keeps the daemon up, with `--json`; `--force` also ends a daemon that answers nobody (`kill_ps::force_kills_a_daemon_that_answers_nobody`, T2);
cut: none crates/acp/src/daemon.rs
cut: none crates/acp/src/swap.rs
---
**Yi leaves when it has nothing left to do.** Quitting the console leaves its server running, which is what
keeps background work alive, but nothing ever ended that server. Now a folder's worker ends after 10 minutes
without use, and the server ends 10 minutes after the last thing it had to do. Chats stay in the list and
load again when they are opened. The next client starts a server as before.

What counts as something to do: a turn, a question, a child, a job or watcher set for later, a box, a kernel
whose variables cannot be saved, a commit in flight, a program running in a terminal, a forked tree no child
holds, a connected client and an unread letter. Whatever Yi cannot be sure about counts. `yi ps` says what keeps the server up. A server
run as a service, started by hand in a terminal, waiting at a relay or with a paired phone stays; only its
workers go.

**One server per socket.** Two that started together could both serve, and one that came while another was
saving found it still answering and left, so nobody served. A lock beside the socket decides now. `yi kill
--force` ends a server that answers nobody, and one that ran out of files answers again once it has some.

**A letter wakes its reader with no server running.** Mailing a request to a stopped session starts one. An
answer or a failure, up to an hour old, starts the session that asked when its worker has ended meanwhile.

**A service survives an upgrade.** On a Mac, launchd saw its process end at an upgrade and started another
every ten seconds for good. That process now stays and tells launchd whether a server still answers. `yi
daemon upgrade` writes the service file again, and loads it on a Mac only when nothing is running there.

**Smaller things.** A chat let go of by an app is sent to it no more. A message over the size limit is
refused by its own number instead of closing the connection. A phone that vanished is noticed after about
two minutes. When the 32 terminals a host allows are in use, one that nobody watches and that runs nothing
makes room. An automatic upgrade waits for a commit in flight and for a box.
