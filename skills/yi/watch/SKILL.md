---
name: watch
description: >
  Wait for a background job, a condition, a file or a time with the `wait`
  tool, which ends the turn and wakes you when the wait ends, and arm durable
  multi-hour watchers for detached local or remote jobs that outlive bash's
  600 s ceiling. Use before writing `sleep`, a poll loop or `bash job=N
  wait=S`, and whenever launching a long training run, remote SSH pipeline or
  multi-hour build, instead of asking the user to check back and type
  "resume".
covers: tool:wait
match_phrases: |
  ask: set watcher | arm a watcher | start a watcher | watch the job
  ask: watch the build | watch ci | watch the pr | wait for ci
  ask: wait until done | wait for build | poll until | keep polling
  ask: check every minutes | wake me when | tell me when finished
  ask: let me know when done | monitor the run | remind me in minutes
  ask: check back later | check back in an hour
near_miss: |
  I watched a film about compilers.
  Is there a skill about watchers?
  Wait, that is not what I meant.
  Should watchers wake the final answer?
  Check the back button on the settings page.
---

# watch

name what you wait on -> `wait` -> the turn ends -> continue when the wake starts your next turn

## The `wait` tool

One call, alone and last in the turn. The turn ends there; nothing holds a process and no request is spent while it waits.

```json
{"on": "job"}
{"on": "job://26", "hold": 120}
{"on": "exec://python3 scripts/forge_pr.py pr status 2473?every=10s", "until": "regex:success"}
{"on": "file:///tmp/build/done"}
{"on": "exec://test -f /work/run.scored?every=1m", "for": "6h"}
{"on": "clock://in 2m"}
{"on": "clock://at 2026-12-02T09:00:00"}
```

- `job` is this session's newest background job, `job://N` a named one. Its result starts your next turn as `<async_result job="N" ran=".." limit=".." after="..">`.
- `exec://<command>?every=<n>s|m|h` runs the command on that cadence. It is met when `until` holds; with no `until`, when the command exits 0. `until` takes `exit=0`, `exit!=0`, `regex:<pattern>`, `json:<dotted.key>=<val|alt>`, or a substring of the output.
- `file://<path>` is met when the path exists.
- `for` is a limit, not an estimate: one hour unless set, and past it the wake says `timed_out`. Leave it out unless the watch must outlive an hour. A met condition wakes you at once whatever the limit is, so a short one only buys an empty turn. Set a short one when the question is whether the job has hung.
- A command `bash` moved to the background is `job`, not a probe on its log: `job` ends when the command does, pass or fail, and has no limit.
- `clock://in 90s`, `in 2m`, `in 3h`, or `clock://at <ISO time>`.
- `hold` (5-300 s) keeps the turn open for the answer instead of ending it. Use it only when the next step in this same turn needs the result. A one-shot `yi ask` and a subagent always hold.

Use a watcher on a todo, below, when the wait should unblock a todo row, needs a `fail_probe`, a `progress` line or a `stall` limit, or runs for hours.

## Arming a watcher on a todo

detach the job -> arm a watcher on a todo (or `yi.watch.create`) -> end the turn -> continue when `<watcher>` wakes you

## When to reach for a watcher

- **Under 300 s, and you need the answer in this turn**: `wait` with `hold`.
- **Over 600 s, or remote over SSH**: detach the job (`nohup`, `tmux`, or remote `ssh host "nohup ..."`), write a PID file and a completion marker (e.g. `.scored` or `.done`), and arm a durable watcher. Never sleep, loop, poll in a turn, or tell the user to type "resume".

## Arming from a tool call (`todo` `block`)

Block the todo item with `watch`:

```json
{
  "op": "block",
  "id": "t2",
  "note": "remote GPU training + scoring pipeline",
  "watch": {
    "probe": "ssh buildhost 'test -f /work/run.scored'",
    "every": "2m",
    "fail_probe": "ssh buildhost '! kill -0 $(cat /work/run.pid) 2>/dev/null && ! test -f /work/run.scored'",
    "progress": "ssh buildhost 'tail -n 1 /work/progress.log'",
    "stall": "30m",
    "timeout": "30s"
  }
}
```

Once all remaining todos are blocked on watchers, end the turn cleanly. Yi polls on the host with zero LLM tokens and wakes the session (even if idle) when `succeeded`, `failed`, or `stalled` fires first.

## Arming and managing from Python (`ipython`)

Use `yi.watch` (or `rlm.watch`, `rlm.watchers`, `rlm.watcher`, `rlm.check_watcher`, `rlm.cancel_watcher`):

```python
w = await yi.watch.create(
    "ssh buildhost 'test -f /work/run.scored'",
    every="2m",
    fail_probe="ssh buildhost '! kill -0 $(cat /work/run.pid) 2>/dev/null && ! test -f /work/run.scored'",
    progress="ssh buildhost 'tail -n 1 /work/progress.log'",
    stall="30m",
    todo="remote GPU training",
)
active = await yi.watch.list()
detail = await yi.watch.show(w["id"])
result = await yi.watch.check(w["id"])
await yi.watch.cancel(w["id"])
```

## Condition syntax

- `success` (default: `probe` exits 0): `exit=0`, `file:<path>`, `regex:<pattern>`, `json:<dotted.key>=<val|alt>`, or substring.
- `fail`: `exit!=0`, `regex:<pattern>`, `json:<dotted.key>=<val|alt>`, or substring on `probe` output.
- `fail_probe`: separate command that exits 0 when the job has failed (for example, remote PID gone without the success marker).
- `progress`: optional command whose last non-empty stdout line updates the live todo row (`(watching: ...)`) and `/watch` status. If omitted, the last non-empty stdout line of `probe` is used.
- `stall`: duration (`"30m"`, `"2h"`, or ms); fires `stalled` if progress output does not change for that long on reachable probes.

## Transient errors and recovery

| Situation | What Yi does | What to do when woken |
|---|---|---|
| Laptop sleeps, SSH exits 255, connection resets, or probe times out | Counts as `transient_retries`, keeps polling, never fires `failed` or `stalled` | Nothing; wait for the real trigger |
| `<watcher trigger="succeeded">` | Unblocks the linked todo and wakes the session with bounded output | Verify the artifact and continue the next todo |
| `<watcher trigger="failed">` | Unblocks the todo with the matched failure reason and output tail | Inspect the remote log, diagnose, and fix or report |
| `<watcher trigger="stalled">` | Unblocks the todo with stall duration and last progress line | Check GPU/process health remotely before deciding to kill or keep waiting |
| Output cut at `MAX_OUTPUT_BYTES` | Emits a `[…]` row naming the cap and rerun command | Fetch the full log with `read` or a targeted remote `tail` |

## User visibility and control

- TUI / console slash commands: `/watch`, `/watch show <id>`, `/watch check <id>`, `/watch cancel <id>`.
- CLI: `yi watch [list | show <id> | check <id> | cancel <id>] [--json] [--session <id>]`.
