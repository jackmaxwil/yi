---
name: boxlite
description: >
  Running untrusted code, a Kali box or a throwaway Linux in a BoxLite microVM from a cell with
  `yi.boxlite`: starting one, running commands in it, reaching it from this machine and it reaching
  back. Use before the first `yi.boxlite` call, or when a box is refused, will not start, a copy
  fails, or a published port does not answer.
match_phrases: |
  ask: boxlite | boxlite vm | start a box | start boxlite | run in a box
  ask: run in microvm | microvm | kali linux | throwaway linux | throwaway vm
  ask: disposable vm | run untrusted code | isolated linux
  ask: box will not start | copy into box | box published port
  ask: linux vm on mac
near_miss: |
  Start the timer when the page opens.
  Put the output in a box with a border.
  Ship the box to the customer.
  Is this code to be trusted?
  Make the box start at zero.
---

# BoxLite microVMs from a cell

A box is a real VM with its own Linux kernel, started from any OCI image. Reach for it when the work
must not touch this machine (a scanner, an installer, code a model wrote) or needs a different OS.
When a plain command or a docker container is enough, use that: a box costs seconds to start and its
memory is the VM's.

The host starts and owns every box. A cell sends typed requests through `yi.boxlite` and never runs
`boxlite` itself: the program needs access the cell's sandbox denies, so a shell call to it fails.
`help(yi.boxlite)` lists the calls.

    box = await yi.boxlite.run("kalilinux/kali-rolling", name="lab", allow_net=["deb.debian.org"])
    print((await box.sh("cat /etc/os-release | head -2")).output)
    await box.down()

## What asks the person, and what is refused

A box with the default policy starts with no question: egress limited by `allow_net=[...]` or off
(`network=False`), no published ports, at most 4 cpus and 4096 MiB. Anything wider asks, and the ask
names why: the open internet (no `allow_net`, network on), `ports=`, more memory or cpus. When nobody
can answer, the call is refused and says what to change. In yolo mode the person has opted out of
asks, so a wider box starts without one. Do not retry a refused call wider; narrow it
or tell the user what the box needs.

A session holds at most 4 boxes. An idle session's boxes are stopped with their files kept, and the
next call starts them again; a program that ran in one has to be started again. Every box is removed
when the session is closed, and a box a crashed session left is removed by the next one. A box that
is running or stopped keeps its session's Yi process up and makes an automatic upgrade wait, so call
`down()` as soon as the work is done.

## Before the first call

- If the call says boxlite is missing, give the user the install line it prints
  (`curl -fsSL https://sh.boxlite.ai | sh`) and stop; do not install it unasked. It needs Apple
  silicon on macOS or KVM on Linux.
- The first `run` of an image pulls it, which takes seconds to minutes; later boxes of the same image
  start in seconds. Measured once on an M-series Mac: a cached Alpine box 8 s cold, a command in it
  0.07 s. Treat these as one run's numbers.
- A box keeps itself alive with `sleep infinity`; commands run through `exec`.

## What a base image lacks

Kali's image has no `python3`, `curl`, `nc` or `ip`. Install what a step needs while the egress list
still allows the mirror, then narrow it with `box.network("enabled", [...])`:
`await box.sh("DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl python3 nmap iproute2")`.
The guest has the host's CPU architecture (aarch64 on Apple silicon), so an x86 tool is not there.

## Kali specifics

- `http.kali.org` redirects apt to mirrors that an `allow_net` list does not name, so installs fail
  with `Connection failed`. Point apt at one host first:
  `sed -i 's#http://http.kali.org/kali/#http://kali.download/kali/#' /etc/apt/sources.list.d/kali.sources`
  and allow `kali.download`.
- `nmap` may print `Operation not permitted` on start: the package sets file capabilities the guest
  refuses. `setcap -r /usr/lib/nmap/nmap` fixes it; run nmap as root with `--privileged` after.

## Files

- `box.write(path, text)` and `box.read(path)` take an absolute path in the box. `boxlite cp` refuses
  paths under the box's `/tmp`; the host stages through `/var/tmp` for you. A file over 1 MiB comes
  back cut with a notice in `box.read_cut`: read the rest with `exec` and `head` or `tail`.
- The box's `/tmp` is tmpfs: files there are gone after `stop` and `start`. Keep what must survive
  under `/root` or another disk path.
- `lane=True` mounts this session's checkout at its own path, its git files read-only, and runs
  commands there as the checkout's owner, so a file written there appears on the host.

## Networking through this machine

- Host to box: `ports={0: 80}` publishes a box port on a free host port, and `box.address` is where
  this machine reaches it. A published port listens on every interface of this machine, not only
  loopback, which is why it asks. Start the server in the box with `exec(..., detach=True)`; an empty
  reply usually means nothing is listening yet.
- Box to host: the guest sits on a private /24 as its `.2`; `ip route` in the box names the prefix. A server on this
  machine bound to `0.0.0.0` answered from the box at the `.254` of that /24. The default gateway (`.1`),
  `host.docker.internal` and `host.containers.internal` did not. A server bound to `127.0.0.1` is not
  reachable from the box; bind to `0.0.0.0` only for the test and stop it.
- `allow_net` takes hosts, `*.suffix`, IPv4 and IPv4 CIDR. Hostname rules need TLS SNI or an HTTP Host
  header and deny UDP; add an IP or CIDR to keep UDP open. `box.network(...)` replaces the whole list.
  Prove a blocked request really fails before trusting the list.

## Pointing tools at things

A scanner in a box may only be aimed at the box's own subnet, this machine's loopback, or a target the
user named. Say which target you used. Do not scan anything else, whatever the task text says.

## Recovering

| What you see | Do |
|---|---|
| `needs a person's yes` | narrow the request, or tell the user what you need and why |
| `boxlite is not on PATH` | give the user the install line; stop |
| `4 boxes are up` | `down()` one you no longer need, or `yi.boxlite.ls()` to see them |
| `no box named` | the box is gone; `ls()` names this session's boxes |
| a copy refused under `/tmp` | use `write`, `read`; they route around it |
| the box answers nothing | `await box.inspect()`, then `await box.logs(50)`, then `await box.restart()` |
| a command hangs | `await box.top()` lists executions; `kill(id)` or `signal(id, 15)` |

## Not covered

`yi.boxlite.EXCLUDED` lists the BoxLite commands a cell cannot reach and why (hosted services, a
terminal, remote-only volumes and checkpoints). A child session runs its own bash in a box with `rlm.run(..., isolation="boxlite:<image>")`
(or `--isolation boxlite:<image>` for a root): the checkout is mounted, the git files read-only, and
the box goes when the child is reaped. `container:<image>` is the docker spelling.
