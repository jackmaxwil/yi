---
name: pairing
description: >
  Pair a phone or laptop with a host by a square code or a typed code, then reach its daemon
  through the relay: `yi daemon pair` on the host, the phone's Camera or `yi host pair` on the
  laptop. No SSH and no Tailscale needed.
match_phrases: |
  ask: pair my phone | pair iphone | pair laptop | pair device | pairing code
  ask: scan qr code | qr code to connect | connect my phone
  ask: connect iphone to yi | daemon pair | host pair
  ask: reach daemon through relay | use yi from phone | phone not connecting
  ask: add my phone | relay not reachable | unpair phone
near_miss: |
  Pair program with me on this parser.
  Test this function on a pair of inputs.
  My phone number changed, update the profile.
  Write code that generates a square image.
---

A new host with no SSH: `yi host file --for <target>` on the laptop writes `./yi-host` (the
release executable for that target triple, e.g. `x86_64-unknown-linux-musl`, checked against its
digest and the release key; an unknown target lists the ones the release has). Run `./yi-host` on
the new machine: it installs to `~/.local/bin/yi` (keeping a newer yi already there), stops a
daemon already running there (while a turn runs it changes nothing and names the session), starts
`yi serve --relay` as the user service `yi daemon send` writes (detached, with a notice, when that
does not work), and prints the relay row and a pairing code. For another code later run
`yi daemon pair code`: running yi-host again restarts the daemon. It needs a relay both machines
reach, and the built-in one answers only on the home network: elsewhere set `relay.url` in its
`~/.yi/config.json` before running it. The public release carries no yi-host. Getting the
file there: email services often refuse executables (zip it, or use AirDrop, USB or a download); a
copy that lost its executable bit needs `chmod +x yi-host`; macOS checks a downloaded or
AirDropped copy with Apple on its first run, so that run needs the internet.

Usage on the host: `yi serve --relay` (yi-host starts it so; once a device is paired, a plain start
waits at the relay too); `yi daemon pair` prints the link
`yi://pair/<26 characters>?relay=<host:port>&host=<name>` and, in a terminal, the square code that
holds it; `yi daemon pair code` prints `Pairing code:  7K4M-2P9Q     (expires in 10 minutes)`;
`yi daemon unpair <name>` (drops the key and cuts that device's open
connections; prints how many); `yi daemon status` prints one row: `relay: waiting at <address> for
paired laptops`, or the last error and when it tries again (1 s doubling to 60 s), or `relay: off`.
On the laptop: `yi host pair [code]` (asks `Pairing code or link:` when no code is given; a
pasted link brings its own relay, and a link in argv is refused, since every process here reads
argv), `yi host forget <name>`, `yi host connect <name>` (stdin and stdout to the host's
daemon, as `ssh <host> yi attach`).
The relay: `yi relay [address:port]` (default `0.0.0.0:7421`) joins a host and a laptop that
name the same rendezvous id, holds no keys and stores nothing; ops runs it, not the model.
Config: `relay.url` (`host:port`, both sides), `relay.listen` (`address:port`, unset by default:
the server on this machine keeps its own relay there and waits at `relay.url`, no `--relay` needed), `hosts.<name>.noiseKey` (written by `yi host pair`).
Keys: `~/.yi/keys/daemon.json` and `~/.yi/keys/client.json`, mode 0600; the host's list of
paired laptops is `~/.yi/paired.json`.

- The square is for a phone: the Camera reads it and opens Yi on "Pair with <host>?"; a tap
  pairs, then "This host calls itself <name>" and a second tap saves and joins it. It holds its own 128-bit secret, not the typed code, so nothing in it is public: the
  relay id is a hash of the whole secret, and a watcher of the relay has nothing to guess at. A
  host waits under one code at a time, square or typed; minting either ends the other's wait.
  Both get the same refusals and limits: ten minutes, three wrong tries, one pairing. The link
  is the square as text: paste it at `yi host pair`'s prompt on a laptop. A host whose own link
  a phone would refuse (its relay is no `host:port`), or one past the 271 bytes a square holds,
  refuses to mint a square and says why.
- "This terminal is N columns; the square needs M": M is the square plus its margin, 37 columns
  for a link up to 78 bytes, 41 up to 106 (the built-in relay's), 45 up to 134. A narrower
  terminal would wrap every row; widen it, or read a typed code out with `yi daemon pair code`. The square is printed last,
  so the lines above it are the ones that scroll away. Yi Desktop's Hosts pane has Pair a phone,
  which asks the daemon it is joined to, on this machine or another, for a square, and drops it
  once spent, expired or replaced.
- The code is eight characters and lives ten minutes. Its first three (`7K4` above) are public:
  they name where the two ends meet at the relay. The other five are the secret. It pairs once,
  and three wrong attempts spend it. Case, dashes and spaces do not matter; O reads as 0, I or L as 1.
- "no host is waiting under this id": the first three characters are wrong, the code is used
  or expired, or the host's daemon is not running with `--relay`. Run `yi daemon pair` on the
  host for a new code.
- "the code did not match; 2 tries left": a wrong secret; type it again. "this code was spent by
  wrong attempts": three wrong secrets ended it, and `yi daemon status` says the same on the host;
  run `yi daemon pair` for a new code. A connection that sends no SPAKE2 message spends no try.
- "this device is not paired with <host>": the host dropped this laptop (`yi daemon unpair`) or
  never paired it. Pair again with a fresh code.
- "cannot reach the relay at <address>": the built-in relay, `relay.example.invalid:7421`, resolves
  only on the home network until the public name is deployed. Set `relay.url` on both sides.
- "no answer at <address>, where a phone or laptop asks": `yi daemon status` asked the relay this
  machine keeps the way another device does, and the line was held. The connection opens, so a
  port check passes; a firewall is dropping the bytes. The user lets the named `yi` file through
  it. A relay started by hand before an update does this on macOS: the firewall cannot match a
  replaced file. Stop it and set `relay.listen`, which moves to the new file within seconds.
- "refused N connections from <address> are open (limit per_address N)", "no bytes either way for
  900 s (limit idle 900 s)", "pairing passed 16384 bytes (limit pairing_bytes 16384)": a relay limit
  tripped and is named; the relay's own log says the same. Close stray connections, or reconnect.
- "no host is named <name>" after `yi host forget`: the laptop dropped the host's key; pair again.
- Trust: the typed code proves both ends the first time, through SPAKE2 whose key keys Noise
  XXpsk0 from its first message, so not even the host's key shows without the code; then pinned
  keys do (Noise KK). A watcher of the relay line has nothing to test guesses against offline:
  each guess is one live attempt, three a code; a square's 128 bits make even that nothing. A
  stranger at the relay can still deny a pairing (take its wait, which the host retakes within
  1 s, or spend the code with three guesses), never take it over. Whoever reads or photographs
  the host's screen in time can pair. Another app on a phone may claim `yi://` and receive a
  scanned link; the one-use ten-minute secret and the question before pairing bound that, and a
  link tied to a domain would close it.
- Order a second client copies: send the opener, the SPAKE2 message and handshake message 1 each
  within 5 s. Read the reply to message 1 as message 2 first and as a refusal (`01` then its
  reason) only if that fails: message 2 opens with a random byte, so one in 256 begins `01`.
  After the handshake the host speaks first, and the laptop pins the host's key only once it has
  read the host's hello. The host then ends the pairing with one more encrypted frame, empty
  on success, else the reason it refused.
- "_yi/open starts an app on this host's own screen, so it is refused for <name>, a paired device":
  a client that came through the relay may not start an app; run it on the host itself. This is
  not a boundary: a paired device can still call `_yi/shutdown` and prompt the agent, which has a
  shell.
- A paired device may mint a pairing code (`_yi/pair_code`), so a paired phone or Mac pairs the
  next device. Unpairing a device does not unpair the devices it paired; unpair each by name.
- "a device named <name> is already paired; unpair it first or pair under another name": pairing
  never replaces a device. `yi daemon unpair <name>` first, or pair under another name.
- Pairing needs a person at both machines: never run `yi host pair` yourself, hand the user the
  command. The Camera offers to open Yi only once the app is installed on the phone.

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
