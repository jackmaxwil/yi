---
issue: Closes #2835
growth: +142 the client's origin, the `_yi/open` refusal and `_yi/unpair`; weighed for deletion: a peer allow-list of methods (refused, the owner wants one verb refused and no other) and a per-client capability record (refused, a name and a verb check are all #2845 and the refusal need)
raise: comments +7, crate acp +135, crate cli +17, tests +153
shares: #2817 the relay stack this branch stands on; its pairing and daemon files are the ones edited here
shares: #2822 the base of this branch; it adds the relay dial and the peer path the origin rides on
shares: #2824 its daemon.rs hunks are apart from the client record, the `_yi/open` check and the `_yi/unpair` route added here
ledger+: daemon (ACP-router supervisor + worker/root) | a client that came through the pairing channel carries its paired name; its `_yi/open` is refused by name and `yi daemon unpair <name>` cuts its live connections (`daemon::tests::a_peers_open_is_refused_by_name_and_a_local_clients_is_not`, `daemon::tests::unpair_closes_every_connection_of_that_name_only`, `host_pair::a_paired_device_cannot_open_an_app_and_unpair_cuts_its_live_connection`)
---
The daemon now records where each client came from: its own socket (local) or the relay, with the name `~/.yi/paired.json` holds for the device. A paired device that sends `_yi/open` is answered "_yi/open acts on this host's own screen, so it is refused for <name>, a paired device; run it from the host itself"; every other method is unchanged, and a local client still opens apps.

`yi daemon unpair <name>` now also asks a running daemon (`_yi/unpair`, refused for a paired device) to close that device's open connections and prints how many; with no daemon running it says so. A client's connection now shuts its write side when the daemon drops it, which is what ends a relay tunnel; before, only the device's next connect was refused. The record is read through `Supervisor::origin`, which the push registrations of #2845 key by name.
