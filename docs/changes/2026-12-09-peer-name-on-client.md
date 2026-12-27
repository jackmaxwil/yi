---
version: 0.1469.0
issue: Closes #2835
growth: +307 the client origin, the `_yi/open` refusal, `_yi/unpair`, the registration check and the pairing verdict frame; weighed for deletion: a peer allow-list of methods (refused, the owner wants one verb refused and no other) and a per-client capability record (refused, a name and a verb check are all #2845 and the refusal need)
raise: comments +13, crate acp +356, crate cli +28, crate types +16, tests +306
shares: #2817 the relay stack this branch stands on; its pairing and daemon files are the ones edited here
shares: #2822 the base of this branch; it adds the relay dial and the peer path the origin rides on
shares: #2824 its daemon.rs hunks are apart from the client record, the `_yi/open` check and the `_yi/unpair` route added here
ledger+: daemon (ACP-router supervisor + worker/root) | a client that came through the pairing channel carries its paired name; its `_yi/open` is refused by name and `yi daemon unpair <name>` cuts its live connections (`daemon::tests::a_peers_open_is_refused_by_name_and_a_local_clients_is_not`, `daemon::tests::unpair_closes_every_connection_of_that_name_only`, `host_pair::a_paired_device_cannot_open_an_app_and_unpair_cuts_its_live_connection`)
---
The daemon now records where each client came from: its own socket (local) or the relay, with the name `~/.yi/paired.json` holds for the device. A paired device that sends `_yi/open` is answered "_yi/open acts on this host's own screen, so it is refused for <name>, a paired device; run it from the host itself"; every other method is unchanged, and a local client still opens apps.

`yi daemon unpair <name>` now also asks a running daemon (`_yi/unpair`, refused for a paired device) to close that device's open connections and prints how many; with no daemon running it says so. A client's connection now shuts its write side when the daemon drops it, which is what ends a relay tunnel; before, only the device's next connect was refused. The record is read through `Supervisor::origin`, which the push registrations of #2845 key by name.

Review fixes: a device the daemon has dropped no longer runs requests as a local client (its reader stops at the next line, and a line from an unregistered client is never handled); a connection whose handshake finished after `yi daemon unpair` is cut at registration; pairing under a name already held by another key is refused with "a device named <name> is already paired; unpair it first or pair under another name", and the laptop is told, which needed one more encrypted frame at the end of a pairing; a second `yi daemon unpair` still asks the daemon to cut live connections; `_yi/unpair` has typed params and result in yi-types, and a call with no name is an error. The `_yi/open` refusal guards one verb, not a boundary: a paired device can still call `_yi/shutdown` and can prompt the agent, which has a shell.

A paired device may mint a pairing code (`_yi/pair_code`), as a client of the host's own socket does, so a paired phone or Mac pairs the next device; review had refused it, and the owner lifted that refusal for the better experience. Pairing by a phone's camera (#2934) relies on it. The cost: a device that was unpaired could have paired another under a new name first, so `yi daemon unpair` names one device, not every device it brought in.
