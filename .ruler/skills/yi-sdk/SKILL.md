---
name: yi-sdk
description: Write a Python program that drives Yi with yi-sdk — ask, run, session, typed answers, approvals, children, lent tools, events, the aio twin, faux-model tests, the daemon, and what raises NotYet
match_phrases: |
  ask: yi sdk | yi python sdk | python sdk | use yi sdk
  ask: script that drives yi | python program drives yi | drive yi from python
  ask: call yi from python | embed yi | automate yi | build bot with yi
  ask: write a bot | yi api from script | run yi from script | notyet error
  ask: sdk session | sdk example
near_miss: |
  Use the AWS SDK to upload a file.
  Write a Python script that renames files.
  Install the Android SDK.
  Is Yi written in Python?
---

# Writing a program with yi-sdk

The program is a parent; a session is its child. Each `yi_sdk` call starts a private `yi acp`
process on stdio, speaks to it, and reaps it. Standard library only, Python 3.11+, and the `yi`
binary found by `bin=`, then `YI_BIN`, then `PATH`. Install from the forge's index or a checkout:
`docs/sdk.md`. Under 0.x only `ask`, `run`, `session`, `prompt` and `Answer` are promised stable.

```python
import yi_sdk as yi

a = yi.ask("What does this repository do?")        # one question, one Answer
print(a.text, a.final, a.cost)                     # final == "stop" on success; str(a) is the text
a.require()                                        # returns a, or raises yi.Failed if final != "stop"
```

A turn that you want to watch is `run`; a conversation that stays is `session`:

```python
for event in yi.run("Refactor the parser"):        # typed events; yi.Text(delta=...) is the common one
    if isinstance(event, yi.Text):
        print(event.delta, end="")

with yi.session() as s:                            # the `with` reaps the child
    s.prompt("Read the auth module.")
    print(s.prompt("Now add rate limiting."), s.id)   # yi.session(s.id), its listed name, or last=True resumes it
```

An `Answer` is never raised away: every ending (`stop`, `error`, `length`, `cancelled`, `denied`,
`asked`, ...) is one `final` value. Endings never raise; opening a session, `answer.require()`, a
`steer` or `cancel` on an ended turn (`yi.Failed`) and a `queue` past 8 (`yi.Busy`) do. `answer.leftovers` lists
the children and services still running when the turn ended, as `list_subagents()` rows.

## Typed answers, timeouts, totals

```python
import dataclasses

@dataclasses.dataclass
class Risk:
    file: str
    line: int

with yi.testing.faux(replies=['[{"file": "src/auth.rs", "line": 41}]']) as model:
    a = yi.ask("List risks.", schema=list[Risk], model=model)   # Yi checks the answer; a.value is built
print(a.value[0].file, a.error)                    # a refused answer ends final "error", a.error says why

with yi.session() as s:
    turn = s.start("Hello")
    a = turn.result(timeout=30)                    # TimeoutError past it; the turn stays live
    print(a.usage.total_tokens, a.events_dropped, s.stats().total_tokens)
```

## Fix it until the check passes

```python
a = yi.ask("Make the failing test pass.", check="cargo test")   # or check=[...], or s.prompt(..., check=)
print(a.final, a.check.kind, a.check.reprompts)    # "check_red" when the stop was not green; kind says why
```

`check=` reruns each command after the run until it exits 0, re-prompting the same session with the
red one's output, at most 3 times (`a.check.cap`). `a.check` is the `check` line `yi ask --check
--json` prints (`green`, `cap`, `deadline`, `ended`, `spawn`, `timeout`); `a.check.cut` names the
rerun when the failure ran past the 20 lines `a.check.evidence` keeps. A command that cannot start raises
`yi.Failed` before any model call; `cancel()` kills the running check and the answer reads `cancelled`.
While the check loop runs, any other prompt or `queue()` to that session raises `yi.Failed` naming the check. The commands are yours, run as
`yi ask --check` runs them: on the host, or in the sandbox when the session was launched walled.

## Queue and catch up

```python
with yi.session() as s:
    turn = s.start("Refactor the parser")
    docs = turn.queue("Then update the docs")      # its own run after this one; s.steer(...) joins this one
    print(turn.result().text, docs.result().text)  # yi.Busy once 8 wait; a cancel or close drops the queue
    for stored in s.events(since=0):               # yi.Stored(id, entry): the store, then each new entry
        cursor = stored.id                         # pass to events(since=cursor) after a reconnect
        break
```

`docs.cancel()` before its run starts drops that one alone. `since=` follows the active branch at
entry granularity (deltas are live only); `yi.EntriesCut` carries `cursor` when a live
commit's ancestry was capped, and `events(since=cut.cursor)` gets the rest. On a daemon session the
replay goes to this client alone.

## Approvals and questions

Fail closed: with no `approve`, every permission request is refused and listed in `answer.denied`.

```python
def cargo_only(call):                              # call.tool, call.args, call.title, call.child
    if call.child:                                 # a child's ask: no args, call.tool may be None
        return False
    return call.tool != "bash" or call.args["command"].startswith("cargo ")

a = yi.ask("Clean up the build scripts.", approve=cargo_only)   # or "auto" (default), "ask", "yolo"
a = yi.ask("Upgrade the driver.", on_ask=lambda ask: ask.options[0].label)   # the model's questions
```

Return `yi.ALLOW`, `yi.ALWAYS`, `yi.DENY` or a bool; None or anything else refuses. Children's
asks reach the same function: `call.child` names the child, `call.args` is `{}` and `call.tool`
is read from Yi's `<tool> requires permission` title, else None. A function keyed on `call.tool`
alone also judges children's calls. Without `on_ask` a question ends the turn `asked` and the next
`prompt` answers it.

## Children

A session's child verbs are the kernel's `rlm` verbs with the same names and keywords, sent as data
with the authority of the program's own kernel cell. `yi.run` (a root's turn) and `Session.run` (a
child) are different verbs on different objects.

```python
with yi.session() as s:
    kid = s.run("Summarise the README.", name="reader")   # rlm.run's keywords: role=, schema=, ...
    print(kid.name, s.result("reader", timeout=60).text)  # also s.wait(), s.status(), s.list_subagents(), s.interrupt()
    s.service("svc", "Answer each request.")              # also s.revoke(), s.delete_subagent(), s.find_models(), s.merge_worktree(), s.discard_worktree()
    print(s.request("svc", "What changed?", timeout=120).reply)  # also s.send(), s.receive(), s.list_agents()
    with s.tree().fork("try") as t:                       # also t.head(), t.log(), t.merge(), t.rewind()
        print(t.diff().summary)
    print(s.memory.search("release steps").hits)          # also s.memory.save(), .read(), .forget()
    w = s.watch("test -f done.flag", every="60s")         # also s.subscribe(), s.check_watcher(), s.resume()
    print(s.tree().check("cargo test").state)             # the command is asked about as a bash call
    s.goal_create("Ship it", token_budget=200_000)        # a client's goal names its budget
    for w in s.watchers():                                # also s.watcher(), s.subscriptions(), s.pause()
        s.cancel_watcher(w)                               # also s.unsubscribe(), s.goal(), s.compact_status()
    plan = s.plan("Ship it")                              # also s.attach_plan(), s.resume_plan()
    t = plan.todo("tests", accept=yi.contract(yi.cmd("cargo test", critical=True)))
    t.start(); t.done()                                   # done runs the check judged at todo()
```

`yi.run(prompt)` / `Session.start(prompt)` is a turn of the root; `Session.run(prompt)` is a
child, and a keyword for the other one is refused naming it. `s.wait(timeout)` is held 1 s to 300 s
by the host (`clamped` says it moved yours). A refusal is `yi.NotYet` (verb not offered),
`yi.Failed` (the host's error, its message as is) or `yi.Busy` (a wait cap; back off). Mail is
from `parent`: a program cannot sign as anyone else, and reaches only its session's children and
inbox. `request` and `receive` block and count toward the same caps as `wait`. A tree's fork is
the session's own. Memory is the checkout's and the user's notes, as a cell's is, three saves a
session. Every command a request runs or arms (a watcher's probe, an `exec://` subscription,
`t.check`, a goal's check) meets the gate a `bash` call with it meets: rules, wall, mode, and an
ask that reaches `approve=` as a `bash` call; a refusal raises `Failed` and stores nothing. A cell a
program sends is judged as the model's `ipython` call; its ask reaches `approve=` with
`call.tool == "ipython"` and `call.args["code"]`. A session holds at most 8 live
watchers and subscriptions a program arms (`Failed` names the cap and
`cancel_watcher`/`unsubscribe`), each ticking at most once a minute (a faster `every` raises
`Failed`); `watch` takes no `todo`, a
`file://` address must exist inside the checkout, links followed, and through a daemon an ask goes
to the requesting program alone; a program's goal needs `token_budget=` (at most 10,000,000) and
it settles only a goal a program made. Standing work is the
session's: a later program stops what an earlier one, a cell or the model armed. A plan view reads
any plan on the checkout; a program changes only a plan a program of its session opened, one live
at a time, every check or command an op sets is judged before the op is stored, a delegate names
`budget=` (1 to 1,250,000 tokens; at most 8 children a plan ever starts), a `block` that polls counts
against the same 8 (the model's waits among them) and the same minute floor, and `intent`, the
person's ops and `set`, `split`, `import` stay refused, as does an adapter address (`NotYet`). In a
cell a plan is the model's own. There is no `plan.run` on a session.

## Your functions as tools

```python
@yi.tool                                           # name, docstring and type hints make the declaration
def order_status(order_id: str) -> str:
    "Look up one order in the shop's database."
    return {"1182": "shipped"}.get(order_id, "unknown")

script = [{"tool": "order_status", "args": {"order_id": "1182"}}, "It shipped."]
with yi.testing.faux(replies=script) as model:
    a = yi.ask("Where is order 1182?", tools=[order_status], model=model, approve=lambda call: call.tool == "order_status")
```

A lent call is asked like any command, so pass an `approve` that allows it. The function runs in
your process on arguments the model chose: Yi checks their types, not their meaning, so validate
them as untrusted input. A raise is a failed result (`TypeName: message`, no traceback);
`@yi.tool(timeout=5)` bounds Yi's wait but does not stop the function. Through a daemon one program
lends a session tools at a time.

## Async

```python
import asyncio
import yi_sdk.aio as ayi

async def main():
    async with ayi.session() as s:
        turn = await s.start("Refactor the parser")
        async for delta in turn.text:
            print(delta, end="")

asyncio.run(main())
```

Sent as a cell inside Yi, the same `yi_sdk.aio` program runs unchanged: `ayi.session()` (no arguments) is the cell's own session over the kernel's host channel, with the cell's authority, and a root prompt, `connect()`, a goal verb (apex/yi#2523), a launch word or any other client raises `ayi.OutsideOnly` (`examples/same_program.py`).

## Tests: never the real home, never the real daemon

`yi.testing.faux(replies=[...])` is Yi's stand-in model: no key, no spend. A reply is a string or
`{"tool": name, "args": {...}}`. Give every test its own temporary `home=` and a scratch git
repository as `cwd=`, or the session writes under the real `~/.yi`.

```python
import pathlib, subprocess, tempfile
import yi_sdk as yi

def test_reviewer():
    with tempfile.TemporaryDirectory() as tmp, yi.testing.faux(replies=["LGTM"]) as model:
        repo = pathlib.Path(tmp) / "repo"
        repo.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
        a = yi.ask("Review.", model=model, home=tmp, cwd=repo)
        assert a.text == "LGTM" and a.cost == 0

test_reviewer()
```

For a daemon test, start `yi serve --socket <path>` in that temporary home and pass that path to
`connect`. Never call `yi.connect()` with no argument in a test: it joins the person's own daemon
at `$HOME/.yi/daemon.sock` and acts on their real sessions.

## A running daemon

```python
d = yi.connect("/path/to/test.sock")               # a running `yi serve`; never started for you
print([row.state for row in d.sessions()])
with d.session(cwd=".") as s:                      # a session the daemon keeps; close() detaches
    print(s.id)
```

A session you join by id can be prompted, watched (`events()`, `pending()`) and nudged (`steer`,
`cancel`), but not reconfigured: a mode word for `approve=`, `model=` and `thinking=` raise `NotYet`.

## Narrowing a session

`scope=` (a glob relative to the tree; a write inside it that no scope names is refused in every
mode, and in the sandbox, in every mode, a shell, a cell or a check writes in the tree only under
a real folder a glob names whole, never `.git`, and never the shared package caches, so a scoped
shell cannot `git commit` or download a dependency) and the launch wall, `deny_write=`, `deny_read=` (paths) and `deny_url=` (URL prefixes), each a
string or a list, are `yi ask`'s `--scope` and `--deny-*` flags on the private session. They only
narrow. A wall git cannot hold (a `deny_read` file git already tracks or stores, a non-ASCII host)
raises `yi.WallRefused` before any model call. With a wall, shell commands run only in the sandbox:
with none, or under `approve="yolo"`, the session runs no shell, and on Linux a web `deny_url`
costs the shell too. A reopen keeps the wall and scope the session was launched with, so the
words need not be repeated; a reopen's `scope=` may only narrow, and a wider one raises
`yi.WallRefused`. Another name for a walled host is not stopped.

```python
yi.ask("Fix the eval harness.", scope="evals/**", deny_write=["secrets"], deny_url="https://")
```

## Rules, a name and a token limit for the root

`allow=` (a rule or a list, each a `permissions.allow` entry: `TOOL PATTERN`, the glob matched
against the call as Yi shows it, so a write is `write write docs/**` and a command
`bash git status*`) lets what it names run unasked, as an approval would: it never gets past a
deny rule, `scope=`, the wall or a protected path, and with a wall or a scope an allowed command runs
inside the sandbox; with neither, where an approved one would (outside for the network or a
credential store). `name=` stores a new session under that title, which
`yi.session(name)` finds from any later process (a reopen takes no `name=`). `tokens=` caps the
root's fresh tokens: a reply that passes the limit keeps a finished answer (`stop`) but runs none
of its tool calls (`lease_spent`), and no model request past the limit is sent, so every later
prompt of that session ends `lease_spent`. A name another stored session already lists under is refused. A rule or name Yi refuses
raises `yi.Failed` with Yi's reason before any model call. `testing.faux` replies take a
`"tokens"` key to test a limit offline.

```python
yi.ask("Tidy the docs.", allow=["write write docs/**", "bash git status*"], name="Docs tidy", tokens=200_000)
```

Where a root works: by default a lane (a git worktree of its own) when `lanes.enabled` allows and the
directory is a repository, else here; `here=True` (or `isolation="none"`) is this directory, and
`isolation="worktree"` is a lane even with lanes off in config or a faux model. Both at once are
refused at launch (`yi.Failed`, exit 2). The wall and scope hold in the lane, each deny entry in both trees.
`isolation="container:<image>"` is a lane whose every command (bash, checks, `spec`, a cell's `bash()`)
and every child's runs in one container of that image; the kernel stays here, and `here=True`, the
deny words and `scope=` are refused with it at launch, since nothing in the container enforces them.

## Launch words on a daemon session

`yi.connect(sock).session(cwd=..., scope=..., deny_read=..., system=..., tokens=...)` sends every other
launch word on that session's `session/new`: the daemon's shared worker binds them to that session
alone, any client that joins meets the narrowing, and a reopen keeps it. A daemon too old for them
gets its new session deleted and the program a `yi.Failed` naming the words.

## NotYet

A word whose door the wire lacks raises `yi.NotYet` naming the issue; nothing is faked. Today:
`role=` and `partition=` on a root (a child takes them); `isolation="container:<image>"`, `session_dir=`,
`unattended=`, a `testing.faux` model and a prompt's `check=` on any daemon session; and
on a joined one a mode word for `approve=`, `model=` and `thinking=`. The table in `docs/sdk.md` is current; read it before reaching
past the five stable names. An older `yi` that does not speak ACP 2 fails at open with `yi.Failed`.

A bot that talks to the forge uses `yi_sdk.kit` (`forge`, `ledger`, `gitrun`, `tape`, `table`, `shadow`), outside the stable promise: `docs/sdk.md`, "The bot kit".
