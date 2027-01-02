---
name: hosts
description: >
  Put a Yi daemon on another machine over ssh with `yi daemon send`, upgrade, read or remove it. Use
  when a person wants Yi to run on a server, a cloud box or a second computer they reach by
  ssh, or asks why a placed daemon stopped. Do NOT use for boxes inside a session (that is
  `isolation`).
match_phrases: |
  ask: daemon on server | put yi on server | install yi on server
  ask: run yi on cloud box | yi daemon send | daemon send
  ask: send daemon over ssh | deploy yi to host | set up yi on another machine
  ask: upgrade remote daemon | upgrade daemon on host
  ask: remove daemon from host | daemon stopped on host | placed daemon died
  ask: list daemon hosts | add host | yi on vps
near_miss: |
  Who is hosting the meetup?
  Send the file to the client.
  Edit /etc/hosts to block this site.
  Which web host is cheapest?
---

# Hosts

Usage: `yi daemon send <user@host> --name <name> [--binary <path>]`,
`yi daemon upgrade <name> [--binary <path>]`, `yi daemon status|remove|checkout <name>`.
Each prints one row per step, a label and what it found:

```
Connect over SSH          ready
Check the host key        known (SHA256:…)
Install Yi                yi <version> at ~/.local/bin/yi
Start the user service    running, survives logout
Record host               forge saved to ~/.yi/config.json
Python for cells          building in the background (yi daemon status forge)
```

`send` records `hosts.<name>` in `~/.yi/config.json`: `ssh` (the destination), `hostKey` and
`remoteUser`, the machine it placed the daemon on. It copies only the Yi executable: no `~/.yi`,
no key, no provider login and no session. The daemon is `~/.local/bin/yi serve` as a systemd user
service (`yi.service`) on Linux and a LaunchAgent (`yi.daemon`) on macOS.

## Reaching for it

- The person runs `send` from their own terminal; it uses their ssh setup (keys, agent,
  `~/.ssh/config`, jump hosts) with `BatchMode`, so it never asks for a password. Hand them the
  one command.
- A released `yi` sends the signed release for the host's system and processor, fetched and
  checked on the laptop; the host needs no access to the forge. A development build is refused;
  `--binary <path>` sends a build that runs on the host.
- A rerun against the same machine and user only reports state. A model provider login on the
  host is the host's own, made there.
- `upgrade` sends this laptop's version and hands the running server over; a session mid-turn
  holds it, and the rows name each one it waits on. The server moves by itself when they finish,
  so the person does not rerun it. A refusal (a kernel variable that cannot be saved) is printed
  as the host said it. It does end a program left running in a terminal on that host.
  It also writes the service file again. A Mac reads the new file only when the service is loaded
  again, which ends the daemon, so that is done when `yi ps` there names nothing that keeps it, and
  the row says so when it waits.
- A daemon without a service (one a console, `yi attach` or a mailed request started) ends by itself
  10 minutes after nothing is left to do. `yi ps` names what keeps one up in `kept up` rows: a
  client, a job set for later, a box, a program in a terminal, an unread request. A daemon that is
  not running is not a fault: the next client starts it.
- `checkout`, run in a git checkout, gives the host its own clone from a git bundle of the current
  branch and `origin/main`, at `~/yi-work/<folder>`; `origin` keeps its URL without the credential,
  and the clone is recorded under the checkout's workspace id. A branch made there comes back with
  `git fetch <name> <branch>`; land it from here, where the forge credentials are. Uncommitted
  files are named, never sent. `send` offers this (default no) after offering to bind the checkout.
- `remove` stops the service and forgets the host. It deletes nothing it finds there: it lists
  every session file under `~/.yi/sessions` and every box under `~/.yi/place`, and leaves
  `~/.local/bin/yi` in place.

## Failures and their fix

- `presents host key …, which your known_hosts does not hold`: the person checks the fingerprint,
  runs `ssh <user@host>` once to accept it, then sends again.
- `now presents host key …` or `a different machine`: the address points somewhere new. Nothing
  was sent. A name stays tied to the machine it was first sent to; pick another `--name`.
- `stops at logout; sudo loginctl enable-linger <user> keeps it`: the host does not let a user
  service outlive logout without root. Only someone with root runs that command; Yi never does.
- A command or a cell that runs out of memory on a Linux host is killed alone, and the daemon and
  its other sessions go on. A daemon placed before this rule still stops with it: `upgrade` writes
  the service file again.
- A second `yi serve` process beside the daemon is the one the service manager started: it stays to
  tell the manager whether a daemon still answers. Leave it; `yi kill` stops both.
- `not running`: the service failed to start; `systemctl --user status yi.service` on the host
  says why.
