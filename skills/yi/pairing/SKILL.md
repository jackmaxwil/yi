---
name: pairing
description: >
  Pair a laptop with a host by a typed code, then reach its daemon through the relay:
  `yi daemon pair` on the host, `yi host pair` on the laptop. No SSH and no Tailscale needed.
---

Usage on the host: `yi serve --relay` (yi-host starts it so), `yi daemon pair` prints
`Pairing code:  7K4M-2P9Q     (expires in 10 minutes)`, `yi daemon unpair <name>`,
`yi daemon status` prints one row: `relay: waiting at <address> for paired laptops`, or the last
error and when it tries again (1 s doubling to 60 s), or `relay: off`.
On the laptop: `yi host pair [code]` (asks for the code when it is not given), `yi host forget
<name>`, `yi host connect <name>` (stdin and stdout to the host's daemon, as `ssh <host> yi attach`).
The relay: `yi relay [address:port]` (default `0.0.0.0:7421`) joins a host and a laptop that
name the same rendezvous id, holds no keys and stores nothing; ops runs it, not the model.
Config: `relay.url` (`host:port`, both sides), `hosts.<name>.noiseKey` (written by `yi host pair`).
Keys: `~/.yi/keys/daemon.json` and `~/.yi/keys/client.json`, mode 0600; the host's list of
paired laptops is `~/.yi/paired.json`.

- The code is eight characters and lives ten minutes. Its first three (`7K4` above) are public:
  they name where the two ends meet at the relay. The other five are the secret. It pairs once,
  and three wrong attempts spend it. Case, dashes and spaces do not matter; O reads as 0, I or L as 1.
- "no host is waiting under this id": the first three characters are wrong, the code is used,
  spent or expired, or the host's daemon is not running with `--relay`. Run `yi daemon pair` on
  the host for a new code. A wrong secret fails the handshake instead; the host waits for a retry.
- "this device is not paired with <host>": the host dropped this laptop (`yi daemon unpair`) or
  never paired it. Pair again with a fresh code.
- "cannot reach the relay at <address>": the built-in relay, `relay.example.invalid:7421`, resolves
  only on the home network until the public name is deployed. Set `relay.url` on both sides.
- "refused N connections from <address> are open (limit per_address N)", "no bytes either way for
  900 s (limit idle 900 s)", "pairing passed 16384 bytes (limit pairing_bytes 16384)": a relay limit
  tripped and is named; the relay's own log says the same. Close stray connections, or reconnect.
- "no host is named <name>" after `yi host forget`: the laptop dropped the host's key; pair again.
- Trust: the typed code proves both ends the first time, through SPAKE2 whose key keys Noise
  XXpsk3; then pinned keys do (Noise KK). Someone watching the relay line learns nothing to test
  guesses against offline: each guess is one live attempt, and the host allows three. The relay
  sees only ciphertext and which keys talk when. Whoever reads the host's screen in time can pair.
- Order a second client copies: after the handshake the host speaks first, and the laptop pins
  the host's key only once it has read the host's hello. Comes with #2865: the host then ends the
  pairing with one more encrypted frame, empty on success, else the reason it refused.
- Pairing needs a person at both machines: never run `yi host pair` yourself, hand the user the
  command.
