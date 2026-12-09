---
name: pairing
description: >
  Pair a laptop with a host by a typed code, then reach its daemon through the relay:
  `yi daemon pair` on the host, `yi host pair` on the laptop. No SSH and no Tailscale needed.
---

A new host with no SSH: `yi host file --for <target>` on the laptop writes `./yi-host` (the
release executable for that target triple, e.g. `x86_64-unknown-linux-musl`, checked against its
digest and the release key; an unknown target lists the ones the release has). Run `./yi-host` on
the new machine: it installs to `~/.local/bin/yi`, starts `yi serve --relay` as a launchd agent or
systemd user unit (detached, with a notice, when neither works), and prints the relay row and a
pairing code. Getting the file there: email services often refuse executables (zip it, or use
AirDrop, USB or a download); a copy that lost its executable bit needs `chmod +x yi-host`; macOS
quarantines a downloaded or AirDropped copy until releases are notarized (Control-click, Open, or
`xattr -d com.apple.quarantine yi-host`).
Usage on the host: `yi serve --relay` (yi-host starts it so), `yi daemon pair` prints
`Pairing code:  7K4-M2P-9QX-RB2-T6H     (expires in 10 minutes)`, `yi daemon unpair <name>`,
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
- Pairing needs a person at both machines: never run `yi host pair` yourself, hand the user the
  command.
