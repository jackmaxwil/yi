---
name: pairing
description: >
  Pair a laptop with a host by a typed code, then reach its daemon through the relay:
  `yi daemon pair` on the host, `yi host pair` on the laptop. No SSH and no Tailscale needed.
---

Usage on the host: `yi serve --relay` (yi-host starts it so), `yi daemon pair` prints
`Pairing code:  7K4-M2P-9QX-RB2-T6H     (expires in 10 minutes)`, `yi daemon unpair <name>` (drops the
key and cuts that device's open connections; prints how many),
`yi daemon status` prints one row: `relay: waiting at <address> for paired laptops`, or the last
error and when it tries again (1 s doubling to 60 s), or `relay: off`.
On the laptop: `yi host pair [code]` (asks for the code when it is not given), `yi host forget
<name>`, `yi host connect <name>` (stdin and stdout to the host's daemon, as `ssh <host> yi attach`).
The relay: `yi relay [address:port]` (default `0.0.0.0:7421`) joins a host and a laptop that
name the same rendezvous id, holds no keys and stores nothing; ops runs it, not the model.
Config: `relay.url` (`host:port`, both sides), `hosts.<name>.noiseKey` (written by `yi host pair`).
Keys: `~/.yi/keys/daemon.json` and `~/.yi/keys/client.json`, mode 0600; the host's list of
paired laptops is `~/.yi/paired.json`.

- The code is fifteen characters, lives ten minutes and works once: any attempt, right or wrong,
  uses it up. Case, dashes and spaces do not matter; O reads as 0 and I or L as 1.
- "no host is waiting under this id": the code is wrong, already used or expired, or the host's
  daemon is not running with `--relay`. Run `yi daemon pair` on the host for a new code.
- "this device is not paired with <host>": the host dropped this laptop (`yi daemon unpair`) or
  never paired it. Pair again with a fresh code.
- "cannot reach the relay at <address>": the built-in relay, `relay.example.invalid:7421`, resolves
  only on the home network until the public name is deployed. Set `relay.url` on both sides.
- "refused N connections from <address> are open (limit per_address N)", "no bytes either way for
  900 s (limit idle 900 s)", "pairing passed 16384 bytes (limit pairing_bytes 16384)": a relay limit
  tripped and is named; the relay's own log says the same. Close stray connections, or reconnect.
- "no host is named <name>" after `yi host forget`: the laptop dropped the host's key; pair again.
- Trust: the typed code proves both ends the first time (Noise XXpsk3), then pinned keys do
  (Noise KK). The relay sees only ciphertext and which keys talk when; it cannot read, change or
  pair. Whoever reads the host's screen within the ten minutes can pair.
- "_yi/open starts an app on this host's own screen, so it is refused for <name>, a paired device":
  a client that came through the relay may not start an app; run it on the host itself. This is
  not a boundary: a paired device can still call `_yi/shutdown` and prompt the agent, which has a
  shell.
- A paired device may mint a pairing code (`_yi/pair_code`), so a paired phone or Mac pairs the
  next device. Unpairing a device does not unpair the devices it paired; unpair each by name.
- "a device named <name> is already paired; unpair it first or pair under another name": pairing
  never replaces a device. `yi daemon unpair <name>` first, or pair under another name.
- Pairing needs a person at both machines: never run `yi host pair` yourself, hand the user the
  command.

## Pushes to a paired phone

Requests, from a paired device only: `_yi/push_register {gateway, token, environment}` and
`_yi/push_forget {}`, both answering `{}`. Stored under the device's paired name in `~/.yi/push.json`
(version 1, mode 0600); `yi daemon unpair <name>` drops it. `yi daemon status` adds a row per device
a post was tried for: `push: <name>: the last post was delivered`, `... failed: <why>`, or `a post is
in flight`, with `; N dropped behind one in flight`. A paired device asking sees only its own row.

- When a session turns to an ask (`requires_action`) or from running to idle, the daemon waits 20 s
  from that first turn and posts once to each paired device, only if the session is still unseen:
  no client was attached when it turned or is attached at the deadline, none sent `_yi/seen`
  since, and the run did not resume.
  A run a person cancelled posts nothing; a run that ends on a question posts `done`.
- The body is `{token, environment, host, sessionId, sessionName, kind}`, kind `ask`, `done` or
  `failed`; `sessionName` is left out when the session has none. The gateway and Apple learn the
  session's id, name and kind, never a command, a diff, a path or a message.
- "is for a paired device": a client of the host's own socket asked; it sees the session itself.
- "<name> is no longer paired with this host": its key was dropped; pair again with a fresh code.
- "a push gateway is an https:// URL ...": plain `http://` is taken only for this machine, so the
  token never crosses a network in the clear.
- A post waits 5 s, follows no redirect, counts only a 2xx as delivered, and is tried once more on
  a timeout or a 5xx, on its own thread; a silent gateway costs the daemon nothing. One post per
  device is in flight at a time; a later one is dropped and counted in the row.
