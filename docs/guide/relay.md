# Running a relay

A host made from yi-host has no listening port: its daemon dials out to a relay and waits there,
and a paired laptop meets it at the same relay. `yi relay` is that service. It joins two
connections that name the same rendezvous id and carries their bytes. It holds no keys and stores
nothing, and it sees only Noise ciphertext. It can drop or delay traffic, and it learns which keys
talk when, but it cannot read, change or pair.

The push gateway beside it is the one exception. When a paired phone registers for pushes, the host
posts to the gateway a session's id and name, the host's name and the kind of wait (`ask`, `done`,
`failed`), with the phone's token; the gateway and Apple learn those, and nothing else of a session.

## Run it

```bash
yi relay 0.0.0.0:7421
```

It logs to stderr, one line at start naming the address and the limits, and one line for every
refusal or cut, naming the limit that tripped.

## On your own machine

Set `relay.listen` in `~/.yi/config.json`, and `relay.url` to the name other devices reach the
machine by, then restart its server:

```json
{"relay": {"listen": "0.0.0.0:7421", "url": "my-mac.local:7421"}}
```

The server keeps the relay for as long as it runs, starts it again from the new file when an update
replaces `yi`, even while sessions hold the server itself on the old one, and waits at `relay.url`
without `--relay`. A relay started by hand stays on the file it started from: after an update the
macOS firewall accepts its connections and drops their bytes. A hand-run relay on the same port
keeps it, and the server's takes over within a minute of it stopping. `yi daemon status` asks the
relay from the machine's own network address and says so when nothing comes back.

## As a service (systemd)

```ini
[Unit]
Description=Yi relay
After=network-online.target

[Service]
ExecStart=/usr/local/bin/yi relay 0.0.0.0:7421
DynamicUser=yes
StateDirectory=yi-relay
Environment=HOME=/var/lib/yi-relay
Restart=always

[Install]
WantedBy=multi-user.target
```

Open TCP 7421 to the public on the relay host and nothing else. The relay keeps nothing in its home,
needs no secrets and no TLS: the channel inside is end-to-end Noise.

## Limits

| limit | value | what trips it |
|---|---|---|
| `per_address` | 16 | a 17th open connection from one source address |
| `idle` | 900 s | no bytes either way on a joined pair, or no peer for a waiting host |
| `pairing_bytes` | 16384 | a pairing exchange past 16 KiB (a real one is under 2 KiB) |

A refusal before the join reaches the client as `refused <why>`; a cut after it reaches both ends
as the relay's notice, which `yi host connect` and the daemon print. A host cut for idleness dials
again on its own.

## Pointing clients at it

`relay.url` (`host:port`) in `~/.yi/config.json` on both the host and the laptop. The built-in
default is `relay.example.invalid:7421`, one constant in `crates/acp/src/relay.rs`; moving it to a
public name is that one line.
