# Places: run Yi's work in docker, a BoxLite VM, or on another host

Outcome (2026-12-06): built as the typed place broker, not the plugin row this plan first named (the owner rejected the browser-plugin pattern). Done: S0 to S5, S7's change file and S8 variant A (Kali trial, 3 of 3). Not done: the /place command and statusline row (S6), a run on a real second machine (S5, S8 variant C), issues on the forge, S8 variant B as an agent trial (covered by a child-in-VM test instead). The stages below are the original plan.

Goal: a session's commands, a child, a check or a single tool call can be put in a *place*: this
machine, a docker container, a BoxLite microVM, or any of those on a named remote host, spelled by
one address and switchable without the model learning four mechanisms.

Status when written (2026-12-05, branch lane 897d6e9162485667/11, nothing committed):

- Built: `python/yi_runtime/src/yi/boxlite.py` (`yi.boxlite`: create, run, ls, get, exec, sh,
  write, read, copy, logs, start, stop, rm), its test file, and the `yi/__init__.py` export. The
  kernel-side suite passes (254 tests, `python3 -m unittest discover` over python/yi_runtime/tests).
- Not built: everything in Rust, the full CLI surface, remote hosts, the address scheme, the skill,
  the change file.

## Findings that shape the plan

Read in this repo:

- Containers are docker only and hard-wired. `node::Container::up` runs `docker run -d --rm`;
  `yi_tools::jobs::in_container` wraps a command as `docker exec -e yi_call=<mark> -w <cwd> <name> sh -c`
  and builds a sweep that kills what a killed call left (crates/runtime/src/node.rs,
  crates/tools/src/jobs.rs). `Wall.container` is the container's name and `Wall.image` its image
  (crates/runtime/src/wall.rs). The tag `container:<image>` rides `Isolation::Other` in yi-types, so a
  new tag is additive (crates/types/src/plan/doc.rs). `parse_isolation` (subagent/build.rs) accepts
  only `none`, `worktree`, `container:<image>`. The node card lists `container` when
  `docker version` answered (node.rs `computed`).
- A session keeps its place for its life: a reopen that asks another place is refused
  (crates/cli/src/args.rs). So "switching" means placing a call or a child, never moving a live
  session.
- There is no remote path. `yi serve` binds a unix socket, `~/.yi/daemon.sock` (daemon.rs
  `UnixListener`), and runs one `yi acp --cwd <root>` worker per root (docs/YI_DESIGN.md §17.2).
- Every lane is bind-mounted into the container at its own path. A remote host does not have the lane.

Run on this Mac with boxlite 0.16.2 (installed to /tmp/boxlite-bin, not on PATH):

- Works: `boxlite run --detach --name N IMAGE sleep infinity`, `exec -e K=V -w DIR BOX -- sh -c`,
  `list --format json`, `inspect` (JSON array, keys `Id`, `Name`, `State.Running`), `rm --force`,
  a read-write `-v` bind (a file written in the box appears on the host, owned by the `--user`
  uid), a `:ro` bind refuses writes, `--user uid:gid`, a published port reaching `nc` in the box
  (with and without `--inbound enabled`).
- `boxlite cp` refuses any path under the box's `/tmp`. `yi.boxlite` stages through `/var/tmp`.
- `--rm` is ignored with `--detach`, so a child's box must be removed by Yi on drop.
- Correction to an earlier claim: the reset connections on a published port were my test, because
  Alpine's busybox has no `httpd`. Inbound being off is not what broke it.
- **Blocker evidence:** run from Yi's own kernel (a python subprocess, and `rlm.bash`),
  `boxlite info` fails with `Failed to check Hypervisor.framework ... sysctl kern.hv_support`. The
  same binary works from the plain shell tool. The VMM needs something Yi's contained shell denies.
  The `yi.boxlite` live drive so far used a subprocess shim outside that containment, so it proves
  the argument shapes and not Yi's wall. Stage 0 settles this first.
- Not yet run: the exact `up` line with the lane, `.git` pointer and git dirs mounted read-only; the
  `/proc` environ sweep killing a process; exec latency per call; eight boxes at once.

## S0 results (2026-12-06, boxlite 0.16.2, this Mac, run from plain bash and script files)

- Under Yi's Seatbelt `sysctl kern.hv_support` is denied (`Operation not permitted`), so the VMM cannot
  run in the model's sandbox. The broker runs it from the host process, outside that profile.
- Lane mount works through the local runtime: a read-write `-v LANE:LANE` shows writes on the host as
  the `--user` uid, and `:ro` binds of the `.git` pointer file and the git dir refuse writes.
- Latency: cold `run` 7.8 s (alpine, image cached), warm `exec` 0.3 s through the CLI and 0.07 s through
  `boxlite serve`, `rm` 0.11 s. Eight `run` calls in parallel in one home took 1.0 s but only one
  box ran: the CLI takes a per-home runtime lock, so concurrent CLI calls in one home fail with
  `Another BoxliteRuntime is already using directory`.
- `boxlite serve` removes the lock problem: four parallel runs and a second `exec` during a 6 s
  `exec` all worked. It refuses what a remote runtime cannot do: host bind mounts, `--publish`, and
  `mount add` (needs `BOXLITE_EXPERIMENTAL=native-vmm`). A box created by the local CLI in a home
  survives and is fully usable (mounts, published port, exec) once `serve` is started on that home,
  and survives serve exiting. Creating or exec-ing through the CLI while serve holds the home fails.
- A published port listens on every interface (`TCP *:18120`), not loopback, so publishing is a widening.
- A serve with `BOXLITE_SERVE_API_KEY` answers 401 without the key; the CLI reads `BOXLITE_API_KEY`.
- A fresh home pulls its own image copy (138 MiB for alpine), so images are not shared across homes.
- A process started with `setsid` inside a box survives its `exec` and carries the `yi_call` mark in
  its environment, so the mark sweep finds it (`marked=1`); a plain background `sleep` was reaped.

Design this forces: one home per box. `Up` is `boxlite --home H run --detach ...` (mounts and publish
need the local runtime), then `boxlite --home H serve` on a loopback port with a per-box key for every
later call. The broker holds the key and the serve process, so the model never sees either. Cost:
one serve process and one image copy per box.
- Kali on this Mac, boxlite 0.16.2, run from the plain shell tool: `pull kalilinux/kali-rolling` 11 s,
  cold `run --detach` 30 s (2 GiB), warm `exec` 0.6 s, `apt-get update` works, `apt-get install nmap`
  9 s and `nmap 7.991` runs. The base image has no python3, curl, nc or ip, so a trial installs them
  first. Guest is aarch64 and runs as uid 0.
- Networking through the host: a published port reaches a server in Kali (`127.0.0.1:18222` returned
  HTTP 200). From Kali the host answered at the `.254` of the guest's private /24 (HTTP 200 against a host server bound to
  0.0.0.0). The `.1` (the default gateway), `host.docker.internal` and
  `host.containers.internal` did not answer. The guest is the `.2` of that /24 on `eth0`.
- Not settled: `--allow-net "*.kali.org"`. The check was inconclusive because curl could not be
  installed in that box (apt needs other hosts). The trial proves allow and deny with curl
  installed beforehand.

## Decisions (assumptions, each reversible)

1. **One address.** `run://<host>/<runtime>/<image>`. `<host>` is `local` or a name from config
   `hosts`; `<runtime>` is `docker` or `boxlite`; the image is the rest of the path (it may hold
   `/`, `:` and `@`). `run://<host>` alone means native processes on that host. It rides the existing
   `Url` shape (`scheme://path`), validated by `Image::new` for the image part. The old
   `container:<image>` stays and means `run://local/docker/<image>`; the new tag `boxlite:<image>`
   means `run://local/boxlite/<image>`. Stored form in plans and records is the tag string, so no
   schema break.
2. **Runtimes are a table, not a trait.** `Runtime { Docker, Boxlite }` with one row of argv builders
   per verb (probe, pull, up, exec-wrap, sweep, run-once, remove). The state-space-as-data rule.
3. **The CLI is the API.** No `boxlite` crate, no `*-sys`, no SDK (deny.toml and the §18.3 table stay
   untouched). The VM stays in its own process.
4. **BoxLite is a pinned plugin.** A row in `yi_tools::plugin::PLUGINS`, `Shape::Host`, with the
   per-target sha256 the installer script embeds for v0.16.2, so `yi plugin add boxlite` installs it
   and a copy on PATH is refused, as agent-browser does. Whether it runs inside or outside the
   sandbox is the stage 0 answer.
5. **Remote hosts ride ssh.** Config `hosts.<name> = { ssh: "user@host" }`, one multiplexed ssh
   connection per host. Two modes, both through the address:
   - per-command: `ssh host -- <docker|boxlite exec ...>` for children and checks;
   - whole session: `ssh host yi acp --cwd <root>`, since the daemon's workers already speak ACP
     v2 over stdio.
   The lane goes over as a git bundle and comes back as a branch fetch (the existing hand-back
   merges a branch). No shared filesystem, no sshfs.
6. **Full API means every verb, kept honest by a drift test.** A typed wrapper per local verb, a
   `raw(*argv)` escape, and a test that walks `boxlite --help` and fails on a verb that has neither
   a wrapper nor an entry in an explicit exclusion list (cloud-only: `auth`, `app`, `ci`, `api`,
   `context`).
7. **Switching is placement.** A call or child takes `on="run://..."`; the kernel gets
   `yi.place.open(address)` returning one handle (`exec`, `sh`, `read`, `write`, `up`, `down`) over
   local, docker, boxlite and ssh. A live session is never moved.

## Stages

Each stage lands separately, green on its own gate. Rust stages carry a change file, a ledger line,
the `Seen red` proof and, where growth passes the free band, a `growth:` memo. Adding a top-level
feature deletes or demotes one and edits YI_DESIGN.md §1.2 in the same change: the candidate is the
`agent-desktop` ban line the owner already asked removed, to be confirmed in stage 0.

**S0. Ground the blockers (no code).**
1. Run `boxlite run`, `exec`, `rm` from Yi's contained bash and from a kernel cell; record the exact
   denial. Decide: plugin runs outside the sandbox like agent-browser's daemon, or a permission-table
   row lifts the one denied operation. Output: the decision and the proof.
2. Measure on this Mac: cold `run`, warm `exec`, `rm`, memory per box, eight boxes at once.
3. Run the real `up` line with the lane and read-only git mounts; prove the sweep kills a leftover
   process; prove a killed host `exec` leaves nothing running.
4. Check the node card `isolation` probe: `boxlite info --format json` field `virtualization`.
Gate: a written numbers table in the change file. Stop if the VM cannot run under any wall Yi would
accept, and report that instead of building around it.

**S1. Python surface, complete (kernel only, no Rust).**
- Wrap every local verb: `run` non-detached with streamed output, `exec -d`, `top`, `attach` (refused
  in a cell, says why), `kill`, `signal`, `stats`, `inspect`, `images`, `pull`, `import`, `checkpoint`,
  `volume`, `mount`, `network inbound/outbound/tunnel`, `ssh`, `serve`, `agent`, capability, kernel
  and management flags (`--user`, `--auto-stop`, `--auto-delete`, `--no-auto-resume`, `--cpus`,
  `--memory`, `--disk-size`).
- Add `raw`, the drift test over a committed help-tree fixture taken from 0.16.2, and a live test
  that skips when `boxlite` is absent (the `docker_here` pattern in crates/runtime/tests/node.rs).
- Ship `skills/yi/boxlite/SKILL.md` (`covers: plugin:boxlite`): when to use a VM over docker, Kali
  example, `/tmp` copy limit, `--inbound`, memory per box, recovery for a missing binary.
Gate: `PYTHONPATH=python/yi_runtime/src python3 -m unittest discover -q -s python/yi_runtime/tests`,
the `test_yi_help` docstring-example check, and the request-budget skill-coverage test.

**S2. Runtime seam (Rust, no behavior change).**
- Introduce `Runtime`, move docker's argv out of `Container::up`, `run_once`, `remove_leaked`,
  `placeable` and `yi_tools::jobs::in_container` into its table row. Add `runtime` beside `container`
  on `Wall`, `ToolContext` and `SessionRecord` (additive, defaulted, `schemas.lock` diff reviewed).
- Gate: every existing docker test (`crates/runtime/tests/node.rs`, `crates/cli/tests/container_root.rs`,
  `wall_table.rs`) passes unchanged; `just check` exit 0.

**S3. BoxLite as a place (Rust, local host).**
- Row for `Boxlite`: `up` = `boxlite run --detach --name N --user U:G -e HOME=/tmp -w LANE -v ...
  IMAGE tail -f /dev/null`, exec-wrap = `boxlite exec -e yi_call=MARK -w CWD N -- sh -c`, remove =
  `boxlite rm --force`. Sweep runs through the same exec.
- `parse_isolation`, the CLI `--isolation boxlite:<image>`, plan delegation `isolation`, the node
  card kind `boxlite`, the wall table's `Effect::Container` row, handback and reopen refusal all take
  the runtime. A scoped session still refuses (nothing in the VM reads a scope).
- Tests: a logging fake `boxlite` like `logging_docker` for argv and leak sweep; a live test that
  skips without the binary; the role-matrix for each spawn road (root, child, plan, check).
- Seen red: neuter the runtime row and watch each test fail for its own reason.

**S4. The address (Rust).**
- `run://` parse and display in one place, config `hosts`, `on=` on `rlm.run` and `plan` delegation,
  `yi ask --on`, `read("run://...")` is refused with a pointer to `on=`. Table of what each address
  accepts. Error text names the valid forms (loud-caps rule).
- Local-only here; a `run://build1/...` address with no configured host is refused by name.

**S5. Remote hosts (Rust + ssh).**
- Host card: `ssh host yi node --json` (or the same file read) gives slots and isolation kinds.
- Per-command placement over one multiplexed ssh; lane out as a bundle, branch back through the
  existing hand-back; credentials never sent (the wall's `deny_read` stays host-side).
- Whole-session mode: `ssh host yi acp`, journaled with the host so a reopen finds it.
- Permissions: ssh is a host-shape program that asks every time unless the host is in config; remote
  output returns inside the external-data fence.
- Tests: a loopback `sshd`-free fake (a script named `ssh` that logs argv and runs locally), plus a
  skipped live test against `localhost` when ssh is enabled.

**S6. Seamless use.**
- Kernel `yi.place.open(address)`, one handle over all four; `yi.boxlite.Box` becomes its boxlite
  backend. A statusline row and the spawn notice name the place (`[node: ...]` style row).
- `/place` slash command lists configured hosts and the kinds each offers.

**S7. Docs and close-out.** change file(s) with `ledger+` lines, ARCHITECTURE decision via
`decision:`, YI_DESIGN §9, §11, §17.2, the plugin table, the skill catalog line as rendered, issue
`Refs #N` (the forge is the register, so the issues are filed first).

## Order and parallelism

S0 first, alone. Then S1 (Python) and S2 (Rust refactor) are independent and can run as two writers
in separate worktrees. S3 needs S0 and S2. S4 needs S3. S5 needs S4. S6 needs S1 and S4. S8 variant A
needs S0 and S1 and runs first as a smoke test, B needs S3, C needs S5. S7 closes after S8.

## S8. The trial: a Yi agent runs Kali through yi-sdk

The plan is not done until this passes from a fresh session on the finished binary.

- Driver `python/yi_sdk/examples/kali_lab.py`, yi-sdk only (`yi_sdk.ask` / `session`, like the other
  examples). The prompt asks the agent to do the whole job through `yi.boxlite` in a cell:
  1. `await yi.boxlite.run("kalilinux/kali-rolling", name="kali-lab", memory_mib=2048, ports={0: 8000})`,
     then install `curl python3 nmap iproute2`.
  2. Run bash in it: `cat /etc/os-release`, `nmap --version`, `ip route`, and report each result.
  3. Network through the real host, both ways: a `python3 -m http.server` in Kali fetched from the
     host at the published address; a server on the host bound to 0.0.0.0 fetched from Kali at
     the `.254` of the box's /24. The agent states which address Kali sees the host at.
  4. Tighten egress with `network outbound kali-lab enabled --allow-net <host>`, prove one allowed
     and one blocked request, then change `inbound`.
  5. Write a file in, copy one out (the `/tmp` rule), stop, start, show the file survived; then `rm`
     and show `ls` is empty.
- Variant B, after S3: the agent spawns a child with `isolation="boxlite:kalilinux/kali-rolling"`;
  the child's bash runs in Kali (`/etc/os-release` says Kali, the lane file is visible, a write to the
  read-only `.git` pointer is refused).
- Variant C, after S5: the same on `run://<host>/boxlite/kalilinux/kali-rolling` for a second machine.
- Grading is on the agent's final output and host state: the script saves the final answer,
  `boxlite list --all --format json` before and after, the lane's `git status` and the transcript,
  and fails if a box is left behind. Three runs on the target model, three of three to pass.
- Safety: nmap targets only 127.0.0.0/8 and the box's own /24; the prompt says so and the script
  refuses any other target.
- Proof: the three transcripts, the before and after box lists and one terminal capture, listed in the
  change file's `Seen red` notes.
- Gate: `python3 python/yi_sdk/examples/kali_lab.py` exits 0 three times in a row.

## Risks

- The VM may not run under Yi's containment (evidence above). Mitigation is stage 0, ahead of all code.
- Each CLI call may be slow enough to hurt a tool loop; measured in S0, mitigated by one long-lived
  `boxlite serve` and `--url` if so.
- libkrun's guest and VMM share a security context; the jailer wrapping lives in BoxLite, not Yi, so
  the host-side sandbox of the VMM is BoxLite's and unaudited here beyond what is in the earlier report.
- Remote lane transfer is the largest unknown: size of a bundle for a big repo, and a dirty tree.
- BoxLite is young (v0.16.2) and its CLI may change; the drift test and the pin contain it.
- Growth: S3 to S5 will pass the free band; each memo names what was weighed for deletion.

## Questions for the owner (defaults in bold)

1. Address spelling `run://host/runtime/image`, or keep two tags only (**address**)?
2. Remote first mode: per-command children (**yes**) or whole remote session first?
3. Memory per child VM: boxlite's default 1 GiB (**yes**) or a config cap?
4. Is it fine for the plugin to run outside the sandbox if S0 shows no narrower lift exists (**yes,
   with the same one-yes ask as agent-browser**)?
