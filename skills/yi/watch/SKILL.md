---
name: watch
description: >
  Arm durable multi-hour watchers for detached local or remote jobs that
  outlive bash's 600 s ceiling, poll with zero LLM tokens across laptop sleep
  and disconnects, and wake the session automatically with evidence. Use
  whenever launching a long training run, remote SSH pipeline, multi-hour
  build, or any detached job instead of asking the user to check back and
  type "resume". Do NOT use for short commands under 600 s: use `bash` with
  `wait=` for those.
---

# watch

detach the job -> arm a watcher on a todo (or `yi.watch.create`) -> end the turn -> continue when `<watcher>` wakes you

## When to reach for a watcher

- **Under 600 s**: use `bash` with `wait=30` and `timeout_secs=600`.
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
