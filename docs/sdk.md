# yi-sdk

`yi-sdk` (import `yi_sdk`) is a Python package for driving Yi from a program. It is standard
library only, Python 3.11 or newer, and lives in `python/yi_sdk/`. Each session it opens is a
private `yi acp` child process on stdio (ACP v2, newline-delimited JSON-RPC), so the binary it
finds — `bin=`, then `YI_BIN`, then `yi` on `PATH`, made absolute against the program's own
working directory and never the session's — is the whole server. This is version 0.1,
stages B through E of the design in apex/yi#2450: `ask`, `run` and `session`, with one root
session at a time, its turns, its events and the answer each turn ends with; the family's verbs on
a session (children, mail, trees, memory, standing work, a goal, a plan, worktree hand-back); a
program's own functions lent as tools; and, through a running `yi serve`, sessions a program
creates there and sessions it joins (see [Joining a running daemon](#joining-a-running-daemon)).

```python
import yi_sdk as yi
print(yi.ask("What does this repository do?"))
```

An example named by its file is that file under `python/yi_sdk/examples/` (the one above is
`examples/ask.py`), and `python_sdk::the_sdk_use_cases_and_every_example_run_on_the_built_binary`
runs each one as a program against the built binary on the stand-in model, the daemon ones under
`python_sdk::the_sdk_joins_a_daemon_session_beside_another_client`. A snippet that names no file is
not run.

## Install

From a checkout of this repository, which is the way in from the public mirror:

```sh
uv pip install ./python/yi_sdk          # or: pip install ./python/yi_sdk
PYTHONPATH=python/yi_sdk/src python3 your_program.py   # or no install at all
```

The program also needs the `yi` binary (`bin=`, `YI_BIN`, or `PATH`). Check an install with
`python -c "import yi_sdk; print(yi_sdk.__version__)"`.

Inside the private forge, the package index for owner `apex` serves released versions; it asks
for your forge user name and a token with `read:package`:

```sh
uv pip install --index-url https://USER:TOKEN@git.example.invalid/api/packages/apex/pypi/simple yi-sdk
```

A release is a tag `yi-sdk-v<version>`, which the `sdk-release` workflow builds and uploads; the tag must say
the version in `python/yi_sdk/pyproject.toml`, the one place the version is written (`yi_sdk.__version__`
reads it back). The binary's `v<version>` tags are a different series and start nothing here. Public PyPI is
not a target. The `yi-sdk` skill (`.ruler/skills/yi-sdk`) teaches an assistant to write programs with it.

## Stability and the binary

The SDK is 0.x. Only `ask`, `run`, `session`, `Session.prompt` and `Answer` are promised stable: a change
to them is a deliberate break, made with a minor version bump. Everything else (events, `connect()` and the
daemon surface, `testing`, `aio`, option words, the `Yi` class) may change in any release.

The SDK's version is its own and is not the binary's. 0.1 is built and tested against the `yi` of the
tree it is tagged from; older binaries are not tested. At open it checks one thing,
that `yi acp` answers `initialize` with ACP protocol 2, and raises `Failed` otherwise. It does not compare
version numbers, so an older binary that speaks protocol 2 but lacks a method the SDK calls fails at that
call. To check up front: `with yi.session() as s: print(s.version)` prints the binary's reported version.

## The verbs

| Verb | Returns | What it does |
|---|---|---|
| `yi.ask(prompt, *, schema=None, check=None, timeout=None, **options)` | `Answer` | `run(prompt).result()`, with the session closed after (a timeout closes it too) |
| `yi.run(prompt, *, schema=None, check=None, **options)` | `Turn` | the same turn, handed back while it runs; its session closes when the turn ends |
| `yi.session(id=None, *, last=False, **options)` | `Session` | a root that stays: new, a stored one by id or by its exact stored name, or the newest in this directory |
| `Session.prompt(text, *, schema=None, check=None, timeout=None)` | `Answer` | one turn on this session |
| `Session.start(text, *, schema=None, check=None)` | `Turn` | one turn, handed back while it runs |
| `Session.stats()` | `SessionStats` | the session's totals (`_yi/stats`): `message_count`, `cached_tokens`, `uncached_tokens`, `total_tokens`, `cost_total`, `unknown_usage` |
| `Session.steer(text)`, `Session.cancel()` | | steer the running turn, or cancel it |
| `Session.queue(text)`, `Turn.queue(text)` | `Turn` | hold a prompt for a run of its own after every run ahead of it (`_yi/queue`); the handle's answer is that run's. See below |
| `Session.events(since=None)` | events, or `Stored` entries | with no `since`, every event of every run from now on; with an entry id (or 0 for the first), the stored entries after it, then each one as it commits. See below |
| `Session.id`, `Session.version`, `Session.close()` | | the session id; the version the binary reported; reap the child (the `with` block does this) |
| `Session.kill()`, `Session.exit_code` | | end now, sending nothing: the child's stdin is closed (Yi then exits and takes its tools' process groups down; it does not on SIGTERM), and after a 2 s grace every group holding one of its processes is stopped, the processes listed again until no new group appears, and all of them killed (Yi's bash tool runs each command in its own). Its processes are those in its session, which a re-parented process keeps, and those below it; Linux lists them from /proc, elsewhere `ps -axo pid=,ppid=,pgid=,lstart=`. A stopped group is always killed, whatever ends the listing, the listing has a 10 s bound, and a listing that fails or runs out says in a warning that only the groups already found and the child's own were killed. From another thread, a turn waiting there ends `error`; a daemon session's connection is dropped. `exit_code` is the child's exit status once it has exited (negative: the signal), else None |
| `Yi.kill()` | | the same end for every session this client started, one still opening or closing included, and the client opens no more: from another thread it bounds a session's whole life, where `timeout=` bounds only a turn. The blocking client's only |
| `Turn` iteration, `Turn.text` | events, text deltas | the turn's typed events, or only its text |
| `Turn.steer(text)`, `Turn.cancel()`, `Turn.result(*, timeout=None)` | `Answer` | `result()` waits for the turn to end; past `timeout` seconds it raises the builtin `TimeoutError` naming what the turn waits for, and the turn stays live for another `result()` |
| `yi.Yi(home=None, bin=None, env=None)` | client | a hermetic home, a specific binary, or the child's whole environment (this program's when None; `home=` still sets HOME); the module functions use a default one |
| `yi.testing.faux(replies=[...])` | model | Yi's stand-in provider answering from a script: no key, no spend |
| `yi_sdk.aio` | | the same verbs with `await` |
| `yi.connect(socket=None)` | `Daemon` | a client of a running `yi serve`; see below |
| `Session.run(prompt, **kwargs)` | `HostSpawnReply` | start a **child** of the session: the kernel's `rlm.run`, its keywords exactly (`yi_sdk._wire.RLM_RUN_KWARGS`); not `yi.run`, which starts a root's turn |
| `Session.wait(timeout=300.0, cursor=None)` | `HostWaitReply` | block until a child moves (`rlm.wait`); the host holds a wait 1 s to 300 s, and `clamped` says it moved yours |
| `Session.result(target, *, schema=None, timeout=None)` | `HostResultReply` | a finished child's answer (`rlm.result`) |
| `Session.status(name=None)`, `Session.list_subagents()`, `Session.interrupt(target)` | `HostMember`s, `HostSubagent`s, `HostInterruptReply` | the family's states, its roster, end a child's run |
| `Session.service(name, brief, restart=3, **kwargs)`, `Session.revoke(target, *, grace_s=30, reason="")`, `Session.extend(target, *, by_s)`, `Session.delete_subagent(target)` | `HostSpawnReply`, `HostRevokeReply`, `HostExtendReply`, `HostSubagent` | start or join a service, take a running child's lease back, extend a live child's work deadline, delete a child |
| `Session.merge_worktree(target, *, check=None)`, `Session.discard_worktree(target, force=False)` | `HostWorktreeMerge`, `HostWorktreeDiscard` | land a finished worktree child's work in this checkout, or drop it |
| `Session.send(target, message, followup=False, ...)`, `Session.request(target, message, timeout=300.0)`, `Session.receive(timeout=300.0)`, `Session.list_agents()` | `HostReceipts`, `HostRequestReply`, envelopes, `HostAgent`s | mail as the session (`parent`): send, ask and wait for the reply, read the session's own inbox, the names it can address |
| `Session.find_models(query="", limit=8)` | `HostModel`s | the models a credential reaches |
| `@yi.tool`, `tools=[...]` | `Tool` | lend the session a Python function the model may call |

`session/prompt` is answered when the prompt is queued, not when the turn ends, and a session can
run on its own (a background child's mail or a heartbeat wakes it). So a turn's events begin at
the `user_message` update carrying the message id its prompt's reply names, and it ends at the
run's end record (`_meta.yi.turn` on the idle `state_update`) whose `messageIds` name that id: a
run ahead of the prompt, one the session started itself, or another client's, is never taken for
it. Every session the SDK opens or resumes asks for these records (`_meta.yi.turns`). A binary
that sends none falls back to the next idle, as 0.1 did.

The child process leads its own process group: closing a session, leaving a turn early (a `break`,
an exception) or dropping the last handle reaps it, and a Ctrl-C reaches the program, which kills
the child and re-raises. When a session cannot open, the error carries the last lines the child
wrote to stderr.

### An answer

```python
print(yi.ask("What does this repository do?"))
```

`Answer` is a frozen record: `text`, `final`, `usage`, `cost`,
`session`, `denied` (each a `yi.Denied`: the refused `call`, a `ToolCall`, and its `reason`), `asked`, `value` (the checked answer to `schema=`, else None), `error` (why
the turn failed, from the run's record or a refused prompt, when it did) and `events_dropped` (None, or how many events
were lost mid-run: the events the caller saw are incomplete, but the answer and usage are right) and `leftovers` (the
session's children and services still running when the turn's run ended, as `HostSubagent` rows in
`list_subagents()`'s words, read from the same roster at that instant; empty when none is, and on a
binary that sends no record) and `check` (how a `check=` loop ended, a `yi.CheckRelease`; None without one). A program can `wait`, `result` or `interrupt` each by its `session_name`. `str(answer)` is the text. `bool(answer)` is true only when `final`
is `stop`, and false for every other ending (`lease_spent` included; a finished answer the limit
let through is `stop`). `final` follows the run's own end: `stop`, `error` (the run failed), `quota` (it failed on a provider's spent quota or credit), `lease_spent` (it passed `tokens=`), `length`, `guard` (Yi's loop guard stopped it), `drained`, `cancelled` (ended by
`cancel()`); `check_red` (the run stopped but its `check=` did not end green); then the SDK's own `denied` (an ask was refused), `asked` (the model asked a question
nobody answered) and `no_answer` (it stopped with no text); and, when another client shares the
session or the program queues, `dropped` (the prompt never ran: the session closed first, or, for
a prompt from `queue()`, the run ahead was cancelled or the turn's own `cancel()` dropped it; Yi
says so per prompt, `_yi/prompt_dropped`; a prompt sent with `start()` waiting behind a cancelled
run is not dropped: it stays queued and runs with the session's next run) and,
only on a binary that sends no record, `shared` (another client's prompt arrived inside this
turn's run: the answer holds the text up to that point). Every ending makes one Answer and
nothing is raised after it; a `timeout=` that runs out is not an ending, and raises `TimeoutError`.

`yi.Failed` is the one exception for a caller who wants one: `answer.require()` returns the
answer when `final` is `stop` and raises `Failed` otherwise, with the answer on `.answer` and how
it ended, and `answer.error` when there is one, in the message. Opening a session raises it too, when `session/new` or
`session/resume` is refused (an unknown id), when no stored session exists for `last=True`, or when
the binary speaks an ACP protocol other than 2; and `Turn.steer`/`Turn.cancel` (and the session's)
raise it, sending nothing, once that turn has ended. An exception raised by your own `approve` or
`on_ask` is not wrapped: the ask it was answering is refused and recorded, the child is reaped, and
the exception propagates.

`usage` and `cost` are the run's record: everything charged to the session after the previous run's
end through this run's end (a worker's first run counts from when that worker opened the session),
so a title, a compaction or a background child's report between two runs is in the next run's
record. When one run took several clients' prompts, each of their answers holds that whole run's
usage, so summing answers counts it more than once: `stats()` is the session's total. The one exception: a cancelled run's settled cost
lands seconds after the run on a row that names no run, and only `stats()` counts it. So once a
session is idle with nothing charged since, its answers' usage plus those settled rows is
`stats()`. When the run reported no usage at all (`usage.unknown`, as a subscription login does),
`cost` is `None`, never a made-up 0. On a binary that sends no record, the SDK sums the turn's
replies and its children's growth instead; it never adds the two. `last=True` picks the stored
session with the newest `createdAt`.

### A typed answer (`examples/typed.py`)

```python
@dataclasses.dataclass
class Risk:
    file: str
    line: int

with yi.session() as s:
    for r in s.prompt("List the riskiest functions.", schema=list[Risk]).require().value:
        print(r.file, r.line)
    print(s.stats().total_tokens)
```

`schema=` takes `str`, `int`, `float`, `bool`, a dataclass (its fields of these same types; a field
with a default or `default_factory` is optional, an `init=False` field is left out), `list[X]`,
`dict[str, X]`, bare `list` and `dict`, `X | None`, or a JSON schema dict. Anything else (a plain
class, a pydantic model, a recursive dataclass, `tuple`, `set`, a `Literal`, annotations that do not
resolve) raises `TypeError` naming the type at the call, before anything is sent. The SDK sends it
as `_meta.yi.schema` with that prompt; Yi checks the reply against it (the subset it decides:
`type`, `properties`, `required`, `items`, `enum`) and the record carries the value, which
`answer.value` holds built as the type named (a dict schema leaves it JSON). Yi's subset has no
union, so `X | None` sends X's schema: a null is refused, and None comes back only for a field the
answer left out. It has no map either, so `dict[str, X]`'s values are unchecked by Yi; a value the
SDK cannot build as X ends the turn `error` (`the checked answer did not build as ...`), as any
build failure does, and the session goes on. An answer the schema refuses ends the turn `error`,
with `value` None and the host's reason on `answer.error` (`answer does not match --schema: $[0]:
missing required property line`, or `answer contains no JSON value`), which `require()` raises in
`Failed`; so does a schema Yi refuses outright (`answer.error` carries its refusal), and a schema
prompt whose run ends with no record (a `yi` too old to answer schemas): a schema never comes back
as a clean stop with no value. A schema prompt never shares a run with another prompt: sent while a run is in flight, it
waits for a run of its own. A steer, a child's answer or a wake still joins its run as any run's,
and the value is the run's final reply checked.

### Fix it until the check passes (`examples/check.py`)

```python
a = yi.ask("Make the failing test pass.", check="cargo test")
if not a:
    print(a.final, a.check)
```

`check=` takes one command or a list, run in the session's working tree (its lane, or this
directory with `here=True`) after the turn's run stops: each must exit 0. While one is red the same
session is prompted again with its output and the commands rerun, the loop `yi ask --check` runs.
It ends at the first of: every command green; the cap, `REPROMPTS` (3) re-prompts, so the fourth red
run ends it; the run ending other than with a stop (an error, a cancel, a deadline); a command that
cannot spawn or outlives its time (`DEFAULT_CHECK_TIMEOUT_MS`, 10 minutes, cut to what the session's
`deadline_s=` leaves). The prompt runs alone, waits for nothing, and gets one record whatever the
number of runs: `answer.usage` is their sum, `answer.text` the last reply.

`answer.check` is a `yi.CheckRelease`, the `check` line `yi ask --check --json` prints: `kind`
(`green`, `cap`, `deadline`, `ended`, `spawn`, `timeout`), `commands`, `reds` (red runs),
`reprompts`, `evidence` (the last failure's header and output, its first `EVIDENCE_LINES`, 20, lines),
`cap` (3) and `cut` (when the failure had more lines: a `[…]` row naming the rerun that shows them; the
model read the whole output, up to the shell tool's own cut). A check not green turns a clean stop into `final == "check_red"`, so
`bool(answer)` is true only for a clean stop with every check green. The model is told, in each
re-prompt, which re-prompt it is of the three, with the check's output fenced as data, not
instructions. A `yi` too old for `check=` answers with no check result; the SDK ends that turn
`error`, naming the binary, so `require()` raises `yi.Failed` and it never reads as green.

A check that cannot start (`jsut check`: the first word of a segment is not on the PATH, or the
shell cannot parse it) raises `yi.Failed` from `ask`, `run`, `start` or `prompt` before any model
call. The commands are the program's, never the model's, and run with the authority `yi ask --check`
gives them: on the host, with no hook, outside the permission gate. In a session launched
with a wall (`deny_*=`) they run in the sandbox with the wall in its profile, as `bash` does, under
`approve="yolo"` too, so a check cannot read or write a walled path or reach a walled host; with no
sandbox to hold it the prompt is refused (`yi.Failed`, naming the missing sandbox). `cancel()` stops
the loop and kills the running check's whole process group; the answer's `final` is then
`cancelled` and its `check.kind` `ended`, with `reds` and `reprompts` saying how far it got. A daemon session raises `yi.NotYet` for `check=`: its worker would run the command with
the daemon's authority, outside its permission gate, so `yi serve` refuses `_meta.yi.check` from
any client. A checked prompt sent while the session is running, or while prompts wait in its queue, raises
`yi.Failed`, so its runs never share the session with a queued one. While a checked prompt's loop is
open the session takes no other prompt: a plain, `schema=` or checked prompt, a `queue()`, and a
steer with no run of the loop's in flight, raise `yi.Failed` naming the running check, since a run
started beside the check would change the tree it reads; the refusal names the running check's
prompt id, never its commands. Send it once the checked turn ends. What the session starts on its
own (a heartbeat, a scheduled wake, mail, a child's answer) waits while the loop is open, a note
already queued may join the loop's own run, and anything held starts once the checked turn ends,
so the turn's record holds only the loop's runs. A `cancel()` during the loop's model run stops
that run first: the cancelled answer arrives after the run has ended, and the next prompt runs. A
cancel, checked or not, takes as long as the run takes to stop. On a session opened with `tokens=`,
each re-prompt's run counts against the limit like any run: once a run crosses it, the next
re-prompt makes no model call, the loop ends, and `final` is `lease_spent` (not `check_red`),
since raising the limit is what lets the check go on; `check` still says how far it got. `allow=`
rules never apply to the check itself: they judge the model's tool calls, and a check is the
program's own command, run under the session's sandbox and wall.

### Queue the next prompt (`examples/queue_after.py`)

```python
with yi.session() as s:
    turn = s.start("Refactor the parser")
    docs = turn.queue("Then update the docs")   # a run of its own, after this one
    print(turn.result().text, docs.result().text)
```

`queue` says the input waits; `steer` says it joins the run in flight. A queued prompt takes a run
of its own once every run ahead of it has ended, so its `Turn` is iterated and waited on as one
from `start()`, and its answer, usage and record are that run's alone. Several queued prompts run
in the order queued. An idle session runs a queued prompt at once. `queue` refuses with `yi.Busy`,
queuing nothing, once `QUEUE_CAP` (8) prompts already wait for the session. A slot frees when the
next queued prompt's run starts (its first event), not when the run ahead's `result()` returns:
the two are a moment apart. A cancel of the running turn (`Session.cancel()`, `Turn.cancel()` on a
started turn, a person's Esc on a daemon session) also drops every prompt queued with `queue()`:
each queued handle ends `dropped`, Yi names each (`_yi/prompt_dropped`), no queued run starts, and
the next prompt sent is the next run. So a program that cancels because something went wrong spends
nothing more before its fix. A queued turn's own `cancel()`, before its run starts, drops that one
prompt (`_yi/unqueue`) and leaves the rest in order (a prompt that waits but was sent with
`start()` is refused by name: a cancel leaves it queued, and a close drops it); its `steer()` raises `Failed`, sending nothing,
until its run starts, and from then on steers that run, as does an ask its run raises go to its
own handle and to `approve`. A queued run meets the session's own narrowing (`scope=`,
`deny_*=`) as any run does. `close()` cancels in the same way, then closes: the running turn ends
`cancelled`, each queued one `dropped`, and none reaches the transcript. The queue lives in the `yi` process and is not stored: when a private
session's process dies, every waiting handle ends `error`, never silently (on a daemon session a
worker's death is the silent case the daemon section names, and `timeout=` is the way out). A
`start()` waits for every turn ahead of it, queued ones included, before it prompts. On a daemon
session (`connect()`) the same method reaches the session's worker, and the same rules hold.

### Catch up from a cursor (`examples/catch_up.py`)

```python
with yi.session() as s:
    a = s.prompt("Summarize the README")
    seen = [stored.id for stored in itertools.islice(s.events(since=0), 2)]   # an entry id is the cursor
with yi.session(a.session) as s:                # a later process catching up
    after = next(s.events(since=seen[0]))       # the entries after the cursor, then each one as it commits
    print(after.id == seen[1], type(after.entry).__name__)
```

`events(since=cursor)` yields `yi.Stored(id, entry)`: `entry` is the stored `yi.Entry` (a message,
a model change, a compaction, …; one the SDK cannot read is `yi.Entry.Other` with the raw JSON),
and `id` is the cursor that resumes right after it. `since=0` starts at the session's first entry.
It replays the stored entries after the cursor (`session/resume` with `_meta.yi.replayAfter`), then
yields each new entry as it commits, so a program that reconnects, or starts listening while a turn
runs, gets every entry once, in order, with no gap at the seam. Both halves follow the session's
active branch: after a rewind or a fork, the entries of the branch left behind are never yielded,
and a cursor on that branch, or one the session does not hold, is refused by name (`Failed`:
`replayAfter: this session's active branch holds no entry …`). Several `events(since=)` iterators
may be open at once on one session; each yields the whole stream. A `yi` too old to know
`replayAfter` would replay from the first entry: the SDK sees the cursor's own entry come back and
raises `Failed` naming that binary as too old, rather than yielding it. An unread feed holds at
most `FEED_CAP` (4096) live entries; one more closes it, and the reader meets `yi.EntriesCut`
(`kept 0 of N live entries`, the cap named) after the entries it held, with the cursor to resume
from. A turn handle that ended, a dropped queued one included, takes nothing more from the stream.

A limit: the SDK has no rewind, but a session can still be rewound under a reader (`_yi/rewind`
from another ACP client of the same `yi acp`, or a future verb). After a rewind, Yi's next live
commit carries the whole new active branch as its ancestors. A reader on `since=` then sees nothing it already had twice (each entry
comes once), but the entries of that branch older than its cursor that it never saw arrive, and on
a long branch the commit can pass the frame cap and end the stream with `yi.EntriesCut`.

A second limit: a session file that two writers numbered alike loads with a note, and a cursor
taken before that reload should be discarded.

The store keeps entries, not the event stream: text deltas and tool progress are live only, so
`since=` is at entry granularity, and an entry's stored form (the whole message, the tool's result)
is the authoritative one. A live entry arrives when the next message commits; an entry that is not
a message rides with it. When one commit's ancestry passes the replay frame's cap (512 entries or
8 MiB), the stream stops with `yi.EntriesCut` at the gap: its message is Yi's own row (`[…] kept K
of N committed ancestors …`), and it carries `kept`, `total` and `cursor`, the last entry yielded;
`events(since=cut.cursor)` replays the rest uncapped. On a daemon session the replay is this
client's alone: Yi tags each replay frame with the id of the resume that asked for it, and the
daemon sends the frame only to that client, so a person attached to the session sees none of a
program's catch-up. A daemon or worker too old to route the replay sends it to every attached
client; the SDK then raises `yi.Failed` (`events(since=): this daemon (<version>) did not send the
replay to this client alone …`), after the fact. Every resume's replay goes only to the client
that asked, a console's included.

### Watch it work (`examples/stream.py`)

```python
for event in yi.run("Refactor the parser"):
    match event:
        case yi.Text(delta=d):
            print(d, end="")
        case yi.ToolStart(name=n, args=a):
            print(f"\n[{n}] {a}")
        case yi.ChildUpdate(name=n, state=st):
            print(f"\n({n}: {st})")
```

Events are Yi's own `AgentEvent`. `Text`, `ToolStart`, `ToolEnd` and `ChildUpdate` are views for
the common cases; every other event is the class generated from `schemas.lock`
(`yi.AgentEvent.MessageEnd`, `yi.AgentEvent.PermissionResolved`, …), and one the SDK does not know
is `yi.AgentEvent.Other` holding the raw JSON. `python/yi_sdk/gen_wire.py` writes
`_wire.py` from the lock, and the guardrails fail when the two disagree. Only the root's events
are yielded, with a `ChildUpdate` for each change in a child's state; a child's own events are not,
so read its output with `s.result` or `s.wait` (see Children, below).

### A conversation (`examples/conversation.py`)

```python
with yi.session() as s:
    s.prompt("Read the auth module.")
    print(s.prompt("Now add rate limiting."))
```

### Pick it up later (`examples/resume.py`)

```python
a = yi.ask("Plan the migration.")
with yi.session(a.session) as s:        # any later process, by the answer's session id
    s.prompt("Go ahead with step 1.")
with yi.session(last=True) as s:        # the newest session in this directory
    print(s.prompt("And step 2.").session == a.session)
with yi.session("Plan the migration.") as s:   # by the name `yi acp` lists it under
    print(s.prompt("And step 3.").session == a.session)
```

A name is matched exactly against the titles `yi acp`'s `session/list` gives the stored sessions
of this directory: a session is listed under its first prompt's words until Yi titles it, so a
name can change. A name no session has, or one several share, raises `Failed` listing the matches.

### Approve each action (`examples/approve.py`)

```python
def cargo_only(call):
    return call.tool != "bash" or call.args["command"].startswith("cargo ")

a = yi.ask("Clean up the build scripts.", approve=cargo_only)
for refused in a.denied:
    print("refused", refused.call.tool, refused.call.args)
```

`approve=` is `"auto"` (the default: Yi's auto policy), `"ask"`, `"yolo"`, or a function of one
`ToolCall` (`tool`, `args`, `id`, `title`, `description`, `rules`, `child`, `patch`) returning
`yi.ALLOW`, `yi.ALWAYS`, `yi.DENY` or a bool; anything else, `None` included, refuses. A function
puts the session in Yi's `ask` mode so it sees every call Yi would ask about. It fails closed: with
no function, every permission request is refused and listed in `answer.denied`, and the SDK never
accepts one on its own.

A `ToolCall` is built only from what the request names: an edit's subject (its call id and
`patch`), or, for an ask with no subject, the root's own `PermissionRequested` event with the same
title, whose call id names a call this turn started. An ask the SDK cannot tie to such a call is
refused without calling the function.

A child's ask reaches the same function. `session/request_permission` carries, for a child's call,
only its title, its `description`, the rule options (`call.rules`), the child's name
(`_meta.yi.asker.childId`) and, for an edit, the call id and the patch: no tool name and no
arguments. So the function sees `call.child` the child's name, `call.args` `{}`, `call.id` the
edit's call id or `""`, `call.patch` the edit's diff or None, and `call.tool` read from the title
when it is Yi's `<tool> requires permission`, else None (an egress or `git push` ask), never a
guessed name. A function written before children reached it, keyed on `call.tool` alone, now also
judges children's calls: `lambda call: call.tool == "write"` allows a child's write too. Check
`call.child` to treat them apart. A function that returns None, or anything but an allow, refuses
the call, a child's included; on a daemon session None leaves the ask to the person, as for a
root's.

A steer that loses the race with its turn's end is refused with `Failed` only if the SDK has
already read that end; one sent in the last moment before it lands in the next prompt, as Yi queues
input for an idle session.

### A person in the loop (`examples/person.py`)

```python
a = yi.ask("Upgrade the database driver.", on_ask=lambda ask: ask.options[0].label)
```

A root's `ask_user` ends its turn, and the next prompt is the answer. `on_ask=` is handed one
`Ask` (`question`, `options`, `default`, `id`; each option an `AskOption` with `label`,
`description`, `preview`) and its return value is sent as that prompt, so the same `Turn` goes on
to the model's reply. Without `on_ask`, or when it returns None, the turn ends `asked` with the
question in `answer.asked`, and `session.prompt(reply)` answers it later. `on_ask` is never called
while a session closes.

A child's question does not reach `on_ask`: it goes to its parent's kernel, and the one door a
client has, `_yi/child_answer`, needs a question id that no frame the SDK reads carries (the child
update shows only a `needs_you` flag with a note).

### Children (`examples/children.py`)

```python
with yi.session() as s:
    kid = s.run("Summarise the README.", name="reader")
    print(kid.name, s.result("reader", timeout=60).text)
```

A session's child verbs are the kernel's own, sent as data over `_yi/host` with the authority of a
cell this program typed into the session's kernel and no more: the same wall, leases, family cap
and permission asks. A `_yi/host` request is not a cell, so nothing is judged as an `ipython` call:
it goes to the verb's handler as the same verb from a cell would, and meets that verb's own gates
(below). They keep the kernel's names and keywords:

| Inside Yi's kernel | On a session | Returns |
|---|---|---|
| `await rlm.run(prompt, **kwargs)` | `s.run(prompt, **kwargs)` | `HostSpawnReply` (`rlm_child_id`, `name`, `session_dir`, `model`, `next`) |
| `await rlm.wait(timeout=300.0, cursor=None)` | `s.wait(timeout=300.0, cursor=None)` | `HostWaitReply` (`state`, `cursor`, `changed`, `causes`, `counts`, `states`, `notes`, `timeout_ms`, `clamped`) |
| `await rlm.result(target, *, schema=None, timeout=None)` | `s.result(target, *, schema=None, timeout=None)` | `HostResultReply` (`name`, `text`, `json`, `brief`, ...) |
| `await rlm.status(name=None)` | `s.status(name=None)` | a tuple of `HostMember`, or the one named |
| `await rlm.list_subagents()` | `s.list_subagents()` | a tuple of `HostSubagent`, `status` in `status()`'s words |
| `await rlm.interrupt(target)` | `s.interrupt(target)` | `HostInterruptReply` (`interrupted`) |
| `await rlm.service(name, brief, restart=3, **kwargs)` | `s.service(name, brief, restart=3, **kwargs)` | `HostSpawnReply`, `attached` true when it joined the running service |
| `await rlm.revoke(target, *, grace_s=30, reason="")` | `s.revoke(target, *, grace_s=30, reason="")` | `HostRevokeReply` (`receipts`, `revoked`, `grace_ms`) |
| `await rlm.extend(target, *, by_s)` | `s.extend(target, *, by_s)` | `HostExtendReply` (`extended`, `previous_deadline_ms`, `deadline_ms`, `by_ms`) |
| `await rlm.delete_subagent(target)` | `s.delete_subagent(target)` | the child's last `HostSubagent` row |
| `await rlm.merge_worktree(target, *, check=None)` | `s.merge_worktree(target, *, check=None)` | `HostWorktreeMerge` (`branch`, `candidate`, `files`, each a `path` with its `added` and `removed` line counts, `merged`; `check`, the red check's `exit` and `tail`, or `conflict_provenance` and `parent_base`, the checkout commit the merge was tried on, when it kept the work on `branch`; `integrated` and `published` when it landed, and `kept_yours`, the paths whose uncommitted edits stayed in the working copy, when it moved only the ref; `next`) |
| `await rlm.discard_worktree(target, force=False)` | `s.discard_worktree(target, force=False)` | `HostWorktreeDiscard` (`branch`, `candidate`, `discarded`, `stopped`, `merged`) |
| `await rlm.find_models(query="", limit=8)` | `s.find_models(query="", limit=8)` | a tuple of `HostModel`; a cut row is printed, as in the kernel |
| `await rlm.send(target, message, followup=False, *, reply_to=, kind=, ref=, conversation=, deadline_ms=)` | `s.send(...)`, the same | `HostReceipts` (`receipts`, each `target`, `state`, `id`, `presented`) |
| `await rlm.request(target, message, timeout=300.0)` | `s.request(target, message, timeout=300.0)` | `HostRequestReply` (`reply`, `envelope`, `receipts`, `timeout_ms`, `clamped`) |
| `await rlm.receive(timeout=300.0)` | `s.receive(timeout=300.0)` | the envelopes (`Envelope`, read by `env["from"]` or `env.from_`), with `timeout_ms` and `clamped` |
| `await rlm.list_agents()` | `s.list_agents()` | a tuple of `HostAgent` (`name`, `role`, `status`) |
| `rlm.tree(name="self")` | `s.tree(name="self")` | a `Tree`; its methods below |
| `await t.fork(name=None, *, at=None, carry=None)` | `t.fork(...)`, the same | a new `Tree` (`name`, `base`, `next`) |
| `await t.head()`, `await t.log(limit=20)` | `t.head()`, `t.log(limit=20)` | a tree id; the commits, one a row, a full page ending in its cut row |
| `await t.diff(against=None, path=None)` | `t.diff(against=None, path=None, offset=None)` | `HostTreeDiff` (`files`, `summary`, `would_conflict`; or a `path`'s `patch`, `cut` past 16 KiB); `offset` starts the page a cut row names |
| `await t.merge(*others)`, `await t.rewind(to, paths=None)`, `await t.discard()` | `t.merge(...)`, `t.rewind(...)`, `t.discard()` | `HostTreeMerge` (`merged`, `summary`, `conflicts`), nothing, `HostTreeDiscard` |
| `await t.check(cmd=None, wait_s=None)` | `t.check(cmd=None, wait_s=None)` | `HostTreeCheck` (`state` green, red, abstain or running; `next` while running; `exit_code`, `output`, `waited_s`, `ran_s`, `why`) |
| `await rlm.host_request("memory.save", {"markdown": ..., "fields": ...})` | `s.memory.save(markdown, fields=None)` | `HostMemorySaved` (`name`, `description`, `kind` read as `type`, `scope`, `updated`, `warnings`) |
| `... "memory.read"` / `"memory.forget"`, `{"name": ..., "scope": ...}` | `s.memory.read(name, scope=None)`, `s.memory.forget(name, scope=None)` | `HostMemoryNote` (`text`, ...), `HostMemoryForgot` |
| `... "memory.search"`, `{"query": ..., "scope": ..., "limit": ...}` | `s.memory.search(query, scope=None, limit=None)` | `HostMemoryHits` (`hits`, `total`, and `notice`, the cut row, when `limit` (5) held some back) |
| `await rlm.watchers()`, `await rlm.watcher(job)` | `s.watchers()`, `s.watcher(job)` | a tuple of `Job`, every watcher the session armed, stopped ones included; one `Job` (its probe state under `watcher`) |
| `await rlm.watch(probe, *, every=, success=, fail=, fail_probe=, progress=, stall=, timeout=, todo=, label=, delivery_mode=)` | `s.watch(probe, ...)`, the same but no `todo=` | the armed `Job` |
| `await rlm.check_watcher(job)` | `s.check_watcher(job)` | `HostWatchCheck` (`watcher`, the `Job` after one probe now, and `summary`) |
| `await rlm.cancel_watcher(job)` | `s.cancel_watcher(job)` | `HostWatchCancelled` (`cancelled`, `id`) |
| `await rlm.subscribe(address, create, *, filter=, batch=, window=, min_interval=, retention=)` | `s.subscribe(address, create, ...)`, the same | `HostHeartbeat` (`job`) |
| `await rlm.subscriptions()`, `await rlm.unsubscribe(job)` | `s.subscriptions()`, `s.unsubscribe(job)` | a tuple of `Job`, stopped ones included; `HostHeartbeatDeleted` (`deleted`) |
| `await rlm.host_request("rlm_heartbeat.update", {"id": ..., "status": "pause"})` | `s.pause(job)` | the paused `Job` |
| `await rlm.resume(job)` | `s.resume(job)` | `HostHeartbeat` (`job`, active again) |
| `await rlm.host_request("goal.get", {})` | `s.goal()` | `Goal` (`objective`, `status`, `token_budget`, `tokens_used`, ...); `Failed` when there is none |
| `await rlm.host_request("goal.create", {"objective": ..., "token_budget": ..., "check": ...})` | `s.goal_create(objective, *, token_budget, check=None, check_timeout_ms=None)` | the new `Goal` |
| `await rlm.host_request("goal.update", {"status": ...})` | `s.goal_update(status)` | the `Goal`, `complete` or `blocked` |
| `await rlm.plan_op("view", {"full": ...})` | `s.plan_op("view", {"full": ...}, *, plan=None, request_id=None)` | `HostPlanReply` (`ok`, `revision`, `text`, `plan`, or `refusal` when `ok` is false) |
| `await rlm.host_request("compact.status", {})` | `s.compact_status()` | `HostCompactStatus` (`tokens`, `context_window`, `percent`, `scheduled`) |

Two `run`s, two jobs. `yi.run(prompt)` (the module's, and `Yi.run`) starts a root's turn and
returns a `Turn`; it is the promised stable name. `Session.run(prompt)` starts a child of that
session and returns a `HostSpawnReply`, as `rlm.run` does in the kernel; a turn of the session
itself is `Session.start`. A keyword meant for the other one is refused naming it: a child's
keyword (`fork=`, `carry=`) on `yi.run` says `a child takes it: Session.run(prompt, fork=...)`,
and a root's (`approve=`, `here=`) on `Session.run` says a root's turn is `yi.run` or `Session.start`. `run` takes exactly the keywords `rlm.run` takes and raises
`TypeError` for any other before sending; `context=` is a map of name to text, since a program has
no kernel variables. `schema=` on `run` and `result` takes a JSON schema dict or the classes
`ask`'s `schema=` takes; with a class, `result(...).json` is built as it. `wait`'s `timeout` is
seconds, sent as the verb's `timeout_ms`; the host clamps it to its 1 to 300 s window and says so
in `clamped`. `result(timeout=)` waits for a running child on a cursor of its own and raises
`TimeoutError` past it; without one a running child raises `Failed`. Each reply is a generated
class that reads by key or by attribute (`r.state`, `r["state"]`), as the kernel's replies do.

Mail from a session is from `parent`, whichever path sent it: a `from` in the payload is read by
nothing, so a program cannot sign as a child. A name reaches only this session's children and its
own inbox; another session's child is `No RLM child matches`. `request` and `receive` block, so
they count with `wait` toward the host's caps (8 open per daemon client, 32 per session) and a
`cancel`, `close` or a dropped connection answers them; their `timeout` is seconds, clamped by the
host (`request` to 300 s, `receive` to 1 to 300 s) and reported in `clamped`. `receive` takes the
session's mail the model would otherwise read, as the kernel's does. A service outlives the
program that started it: `delete_subagent`, `revoke` or the session's close end it.

A tree is a checkout's: `self` is the session's files, and a fork a session makes is reached by
name only from that session, across a close and resume (a program asking for another session's
fork is told `no tree named`, though a cell on the same checkout still reaches it; a `Tree` one
session made is refused by another's `tree()`), and is discarded when its session is deleted. A
cut in `diff` or `log` names the session's own call for the rest, such as
`tree.diff(tree="self", offset=8)`, which is `t.diff(offset=8)` here, where a cell is told
`read("tree://self/", offset=...)` or `t.log(limit=...)`. The kernel's `both` and `absent`, built
on `check` in the kernel's own Python, are not on a session; `t.check()` is, and a red one gives the
host's `output` with no `rows`, which the kernel parses out in its cell.

Every command a session's request would run or arm is judged when the request arrives, before
anything is stored or run, exactly as a `bash` call with that command is in that session (a
kernel cell a program sends is judged as the model's `ipython` call instead, as Options says
below): the user's gate rules, the wall, the permission mode, and an ask where `bash` would ask. That covers a
watcher's `probe`, `fail_probe` and `progress`, an `exec://` subscription's command, `t.check`'s
`cmd` (with none, the project's configured `check.gate`, which is asked about like any other), and
a goal's `check`, both when it is set and when `goal_update("complete")` runs it, and
`merge_worktree`'s `check`, before the child's work is touched. The ask reaches
`approve=` as a `ToolCall` with `tool` `"bash"` and `args` `{"command": ...}`; with no callable it
is refused, as every ask is. A refusal raises `Failed` naming why (`Permission denied: ...`, or a
rule's own words) and leaves nothing stored. An approval covers that command once: a request with
any other command is asked about again. Through a daemon the ask goes to the program whose
request raised it, under that request's own id, and to no other client of the session; with that
program gone it is refused, never left for another to approve. `yolo` runs it unasked, as `bash`
does; a gate rule still refuses it. An installed adapter's address (`webhook://...`) is refused by `subscribe` with
`NotYet`: an adapter runs on the host outside the sandbox, where no `bash` judgment holds. A
`channel://` subscription is judged by the source feeding that channel, which its ticks keep
running: an `exec://` source is asked about, an adapter source refused; so is a `resume` of a
job a cell armed. A `resume` of a stopped job is refused before anyone is asked, and one whose
own schedule runs oftener than the floor below is refused too. A `file://` address names a file
that exists inside the session's checkout with its links followed, and each tick reads it only
while its real path stays inside: a link swapped in later reads nothing and says why. A program's
watcher or subscription ticks at most once a minute (`CLIENT_FLOOR_MS`, 60 s; a faster `every` is
refused with `Failed`, not slowed), `check_watcher`
runs a watcher's probe at most once a minute per watcher (the refusal names when the next is
allowed), `watch` takes no `todo` (a firing watcher would unblock and write to a plan row),
`subscribe` takes no `intent`, `overlap` or `catchUp`, and a `retention` is a `count` of 1 to
256 (`DEFAULT_RETENTION`) with an optional `age`; a key the verb's shape does not name is refused.

Standing work belongs to the session, as children do: it outlives the program that armed it, and
a later program stops it with `cancel_watcher` or `unsubscribe`, whoever armed it and whether or
not that client is still connected (a `job` is an id or the `Job` a read returned). A program arms
a watcher or subscription only while the session holds fewer than 8 live ones
(`STANDING_PER_SESSION`), counting those its cells and its model armed and paused ones; past it,
`Failed` names the cap, the count and the calls that free a slot. A cell is not held to it. A
program's goal names a `token_budget` of 1 to 10,000,000 (`goal_create` takes it as a required
keyword, and the host refuses a goal without one) and a `check_timeout_ms` of at most 600,000
(`DEFAULT_CHECK_TIMEOUT_MS`), and a program completes, blocks or replaces only a goal a program
created, never a live one the person or the model set (a finished one does not stand in its way,
and the person or the model rewriting a program's objective makes the goal theirs): once the session's turns on it have spent that
many fresh tokens, the goal turns `budget_limited`, the model is told so in one more turn to wrap
up, and no continuation follows. A session holds one unfinished goal at a time; nothing counts
how many budgeted goals a program creates one after another, which spends no more than sending
that many prompts would.
Watchers, subscriptions and the goal are the session's own; another session's job is refused as
unknown to it. Plans are the checkout's: `plan_op("view")` reads the session's latest plan, and
`plan=` reads any plan on the checkout, another session's included, as a cell's view does.
`pause` and `resume` reach only a live job: a stopped one is refused for both, and a resume runs
the command judged when the job was armed. A `plan_op` view takes no `artifacts` and no `args`
but a bool `full`; the other ops are below, under a plan. A view's
text shows ready, running and blocked todos, at most 8, and its cut row names the call for the
rest of that plan, `plan.op(request_id="all", op="view", plan="<id>", args={"full": true})`, where
a cell is told the `plan` tool's; `plan` in the reply holds every todo either way. A cell never
reads a goal's `status`, which the kernel's reply envelope overwrites; a session reads it.
`check_watcher` runs a probe judged when the watcher was armed, which runs on its interval anyway,
so it is not asked about again.
Memory reaches what a cell's does: the repository's notes, then the user's global ones, shared by
every session on the checkout or the machine; a session saves at most three notes, its cells' and
its program's together, and a fourth is refused naming the cap, as is a note over 8 KiB as stored,
front matter and `fields` included.

A refusal carries the host's own message: `NotYet` for a verb the host does not offer a client
(`-32001`), `Failed` for an error the verb's handler raised (`-32002`) or a payload that does not
fit (`-32602`), and `yi.Busy` (a `Failed`) for a wait refused at a cap (`-32000`, naming the cap
and what frees a slot), so a program can back off and retry. A child's permission ask reaches the
session's `approve=` like any other, with `call.child` its name (see below).

### A plan (`Session.plan`)

`s.plan(goal)` is the kernel's `yi.Plan.create`: it opens a plan this program may change and
returns a `Plan` with the kernel's verbs and argument words, each one `plan.op` request: `todo(key,
label, after=, delegate=, accept=)`, `refresh()`, `supersede(reason)`, `ready()`, `plan[key]`, and
on a `Todo` `start`, `submit`, `done`, `fail`, `block`, `unblock`, `retry(delegate=)`,
`decompose`, `result` and `cancel`. A `Plan` reads `id`, `goal`, `revision` and `todos`; a `Todo`
reads `key`, `label`, `attempt` and `child`, and its `state()` refreshes the plan and returns the
todo's state. `s.attach_plan(id)` joins a plan (with no id, the session's
open plan, which is how a later program finds one an earlier program opened) and
`s.resume_plan(id)` reattaches through `repair`. `yi_sdk.contract`, `cmd`, `schema`, `example`,
`Writer` and `Reader` build a check and a delegate as the kernel spells them; `schema` and
`example` take the value itself, since a `local://` url is read by a kernel cell.

```python
with yi.session(approve=lambda call: call.args["command"].startswith("cargo test")) as s:
    plan = s.plan("ship logrotate-lite")
    tests = plan.todo("tests", accept=yi.contract(yi.cmd("cargo test -q", critical=True)))
    tests.start()
    tests.done()                                   # runs `cargo test -q`, the string judged above
```

Every command an op sets is judged when the op arrives, before anything is stored, as a `bash`
call with it is: a contract's `cmd` checker and `example` runner, a delegate's `accept` command, a
`block`'s `exec://`, probe or watcher commands, at any depth of `todo`, `decompose`, `retry` and
`supersede`. A refused op raises a `yi.PlanError` carrying the host's `code` and `kind`: `Refused`
for a gate's rejection or a contract `done` did not pass (its `verdict`), `Stale` for a `done` on an
attempt the todo has moved past, and, before anything is sent, `SpecDrift` for a `todo` redeclared
differently from the one the plan holds. A rejection leaves the plan as it was, and `done` runs the
checks byte for byte as judged (a check is named by its content's digest); a check that runs after
the program left runs those bytes, and an ask it raises goes to whoever is attached then. A program
changes only a plan a program of the same session opened, and a session holds one such plan live
at a time; any other plan it reads, and the person's or the model's edit of a program's plan makes
the plan theirs. A `block` whose wait polls (a watcher, an `exec://`, `file://`, `clock://` or
channel address) counts against the session's 8 standing jobs, the model's own todo waits among
them (a model holding 8 leaves a program none), and ticks at most once a minute; unblocking,
dropping or settling the todo frees its slot, and the scheduler's own stop verbs refuse a todo's
wait. A delegate starts its child through the same spawn `s.run` uses and names its token lease,
`Writer(..., budget=200_000)` or `Reader(budget=...)`, 1 to 1,250,000; a program's plan starts at
most 8 children ever, the engine's own retries included and no `supersede` resetting the count; a
delegated todo past that stays pending. A todo's `intent` and `waived` are the model's words
and refused from a program: the host cites the person's latest message itself. `accepted_by_user`, `resolve`, `fuse_reset` and a `repair` with
resolutions are the person's and are refused as they are to a cell; `set`, `split`, `reorder`,
`add_edge`, `reconcile`, `import` and `program` are not offered. The kernel's scheduler,
`plan.run`, is not on a session: a program starts and settles its own todos, and the engine starts
and settles a delegated one when its child ends.

In a kernel cell `s.plan` and every verb above go through the cell's own `plan.op`: the plan is
the model's, as one `rlm.plan_op` opens, no lease is asked for, and a program outside Yi later
reads it and changes nothing.

One program runs unchanged outside Yi and as a cell inside it, with the same result, through the
async twin: the kernel binds `rlm` to its module, and a program binds `rlm` to the session.

```python
import json
h = await rlm.run("say hi", name="kid")
res = await rlm.result("kid", timeout=60)
st = await rlm.status("kid")
kids = await rlm.list_subagents()
print(json.dumps([h.name, res["text"], res["json"], st["state"], [k.status for k in kids]]))
```

A tree round trip runs the same way, forking the session's files, reading and folding the fork:

```python
import json
t = rlm.tree()
f = await t.fork("probe")
d = await f.diff()
m = await f.merge()
await f.rewind(await f.head())
await f.discard()
rows = await t.log(1)
print(json.dumps([f.name, str(t), len(f.base), d["summary"], d["would_conflict"], m["summary"], len(rows)]))
```

A mail round trip runs the same way, the child's reply arriving as the request's answer:

```python
import json
await rlm.run("say hi", name="kid")
await rlm.result("kid", timeout=60)
sent = await rlm.send("kid", "note this")
got = await rlm.request("kid", "what is the answer?", timeout=60)
heard = await rlm.receive(0)
agents = await rlm.list_agents()
print(json.dumps([sent["receipts"][0]["state"], got["reply"], got["envelope"]["from"], got["envelope"]["to"], len(heard), [a["name"] for a in agents]]))
```

Outside, `exec` it with `{"rlm": session}` for an `aio` session (compiled with
`ast.PyCF_ALLOW_TOP_LEVEL_AWAIT`); inside, send it as a cell. What is identical: the verb names,
keywords, the payloads sent, the replies' fields and values, and reading them by key. What is not:
the kernel's `rlm.run` returns an `RLMSpawnHandle`, whose `session_dir` is a `Path` and which has
`.result()` and `.state`, where the session returns a `HostSpawnReply` with neither; the kernel's
`list_subagents` gives `RLMSubagent`s (with `active_session_id`), the session `HostSubagent`s; an
unknown name in `status` raises the kernel's `NoSuchChild` and the session's `Failed`; and the
blocking twin cannot run the same text, since the kernel's verbs are awaited; `receive` gives the
kernel a list and the session a tuple carrying `timeout_ms` and `clamped`; `delete_subagent` gives
an `RLMSubagent` and a `HostSubagent`; `find_models` gives `RLMModel`s and `HostModel`s; a tree's
`diff` and `merge` give the kernel a `Reply` and the session a `HostTreeDiff` and `HostTreeMerge`,
`log` a list and a tuple; and the kernel has no `memory` object, so its cell spells each memory verb
as `rlm.host_request`; the watch and subscription reads give the kernel dicts and the session
`Job`s; the kernel's `Plan` methods are awaited where a session's block, and the session has no
`plan.run`. The kernel's other verbs (`ask`, `fetch`) are not on a session yet.

### Your functions as tools (`examples/tools.py`)

```python
@yi.tool
def order_status(order_id: str) -> str:
    "Look up one order in the shop's database."
    return {"1182": "shipped"}.get(order_id, "unknown")


script = [{"tool": "order_status", "args": {"order_id": "1182"}}, "It shipped."]
with yi.testing.faux(replies=script) as model:
    a = yi.ask("Where is order 1182?", tools=[order_status], model=model, approve=lambda call: call.tool == "order_status")
print(a)
```

`@yi.tool` (or `@yi.tool(name=..., timeout=...)`) lends a function: its name, its docstring as the
description, and an input schema from its type hints, by the conversion `schema=` uses. What that
conversion refuses, a parameter with no hint, `*args`, and a name that is not 1 to 64 of `A-Z a-z
0-9 _ -` raise at decoration; a name Yi's own tools, hooks or MCP tools go by is refused by Yi when
the session opens, as `Failed` carrying Yi's message. `timeout=` is the seconds Yi waits for the
answer (`timeoutMs`; 60 s when absent) before failing the call. Pass tools as `tools=[...]` to
`ask`, `run`, `session` or `connect(...).session`.

Yi refuses the session at open, as `Failed` naming the limit, past any of these: 32 tools, a
description (the docstring) of 4096 bytes, an input schema of 16384 bytes as compact JSON, and a
wait of 1 ms to 600 s (`CLIENT_TOOL_WAIT_MAX_MS`, 600000). `timeout=` is rounded to whole
milliseconds, so one under a millisecond is a wait of 0 and refused like one past 600 s. A
parameter typed `X | None` with no default is left out of `required`: when the model omits it, the
function gets `None`; a parameter with a default gets its default.

Arguments that do not fit never reach the function. Yi checks a call's arguments against the
schema before the program hears of it, and the SDK refuses an argument the function does not
declare before calling it: the model reads `TypeError: lookup takes no argument country; it takes
city, units, so the call was refused before it ran`. The call is then asked like any command of
unknown effect, whatever the session's rules: `approve=` sees a `ToolCall` with `tool` the lent
name and `args` the arguments, Yi's classifier never answers it, `approve="yolo"` runs it unasked,
and with no function `auto` and `ask` refuse it. A session started with `deny_read`, `deny_write`
or `deny_url` refuses every lent call, since Yi cannot see what the function reaches. On a daemon
session with no `approve=`, an ask from this program's own turn is refused, and an ask from a turn
it did not start (a person's, another program's) is left unanswered for that client. Only the
model calls a lent tool: a kernel cell that calls one is refused. A lent tool has that one
permission class and `@yi.tool` takes no `kind=`: the tool runs inside the program, and the
program's own `approve=` already decides each call. The SDK has no helper that installs a function
as a permanent tool for every session; such a tool is an executable under `~/.yi/tools`, as
[YI_DESIGN.md §7.1](YI_DESIGN.md#71-table-and-trait) describes.

A lent function runs in this program's own process, with this program's rights, on arguments the
model chose. Yi's schema check and the person's approval stand between them, but the schema checks
types, not meaning: validate inside the function as you would any untrusted input (a path, an id,
a query), and lend nothing that does more than the model should be able to do.

The function runs off the session's reader, on a daemon thread of its own (in `aio` an `async def`
is awaited as a task and a plain function runs on a daemon thread), so a slow or raising function
never stops the reader, and two calls in flight are answered each by its own; Yi itself runs one
session's lent calls one at a time today. A `str` return is the result as is, anything else
compact JSON; an `Exception`, or a value JSON cannot hold, is a failed result reading
`TypeName: message` (the exception's own message, so keep secrets and paths out of it), never a
traceback, and the session goes on. A `KeyboardInterrupt` or `SystemExit` in the function, or an
`async` one's cancellation, is answered the same way first and then raised on. The model reads at
most 65536 bytes of a reply; a longer one is cut at a character with a `[… kept K of N bytes of the
client's reply: CLIENT_TOOL_REPLY_MAX is 65536 …]` row. A call past its `timeout` is a failed
result naming the wait; the function is not stopped, and its late return is dropped by Yi and by a closed session alike,
without an error. Closing a session, or the end of `asyncio.run`, does not wait for a function
still running. Through `yi serve` one client lends a
session its tools at a time: while the lender is attached, another program's `tools=` on that
session is refused, and the lender's leaving takes them back: a call in flight fails saying it
may or may not have run, and a call made after the lender left fails saying it never reached it.
A private session ends with its program, so a call in flight then is never answered; when the
session is reopened, the model reads `No result provided` for it. Children do not see lent tools.

### Test your own program (`examples/faux_test.py`)

```python
def test_reviewer(tmp_path):
    with yi.testing.faux(replies=["LGTM"]) as model:
        a = yi.ask("Review.", model=model, home=tmp_path)
    assert a.text == "LGTM" and a.cost == 0
```

A reply is a string, or `{"tool": name, "args": {...}}` for a tool call the model makes.

### Async (`examples/aio_ask.py`)

```python
import yi_sdk.aio as yi
print(await yi.ask("What does this repository do?"))
async with yi.session() as s:
    turn = await s.start("Refactor the parser")
    async for delta in turn.text:
        print(delta, end="")
```

The blocking and async twins share one protocol core; only the pipes differ, and a callback may be
`async def`.

### The same program inside Yi (`examples/same_program.py`)

A program written against `yi_sdk.aio` runs unchanged as a cell in a Yi session's kernel. There,
`yi_sdk.aio.session()` is the cell's own session: each family verb (children, mail, services,
trees, memory, watchers, subscriptions) goes over the kernel's host channel, `rlm.host_request`,
instead of a `yi acp` process, and its reply is read by the same typed code. The SDK knows it is
in a cell by the kernel's `rlm` module, its comm and a live kernel, in the environment Yi starts
its kernel with (`RLM_CONTEXT_VALUE_CAP`), so a foreign Jupyter kernel that can import `rlm` is
not taken for one.

```python
async with yi.session() as s:                     # outside: a private yi acp; in a cell: the cell's session
    await s.run("Say hello.", name="greeter")
    said = (await s.result("greeter", timeout=60)).text
    fork = await s.tree().fork("probe")
    diff = await fork.diff()
```

Inside, the program has the cell's authority and no more, exactly as `rlm.*` calls in the same
cell do. The SDK adds no door and no gate of its own there: a verb the cell may call, it may call,
and the host judges it as it judges the cell.

The rules ACP adds for a client therefore do not run in a cell, and their errors never come back there:

- the cap on open waits (`yi.Busy`, -32000): `except yi.Busy` never fires in a cell;
- payload shape refusals (-32602): a malformed payload meets the verb handler's own check instead;
- the client-only rules: the keys a payload may carry and plan ops past `view` (`yi.NotYet`,
  -32001), and the floor on a watcher's interval and the cap of 8 standing jobs (`yi.Failed`,
  -32002).

What only a client outside can do raises `yi.OutsideOnly` (a `yi.Failed`) inside, before anything
is sent, saying why and what to call instead: prompting the session (`prompt`, `start`, a
`schema=` turn, module `run` and `ask`), since the cell runs inside that session's turn and the
prompt would wait on itself (start a child instead); `connect()`; `stats()`, `steer()`,
`cancel()`, `events()` and `pending()`, which are a client's ACP calls (so a cell never gets an
`Answer` or its `leftovers`: it reads the family with `list_subagents()` or `status()`); `kill()`, since no
process of the program's holds the session; and the goal verbs (`goal()`, `goal_create()`,
`goal_update()`), because the kernel's host channel drops a reply's top-level `status`, which is a
goal's state, so a cell would read a goal with none (apex/yi#2523). `session()` takes no
arguments there: `model=`, `cwd=`, `here=`, `system=`, `approve=`, `on_ask=`, `tools=`, `scope=`, the deny words, an `id`
or `last=True` each pick or launch a session, and the cell's is already running, so each raises
rather than being dropped (a child still takes `model=`: `s.run(prompt, model=...)`). `s.id` is
None, since a cell is not told its session's id. Every other way to reach Yi raises too in a
cell: `yi_sdk.aio.Yi(...)`, the whole blocking `yi_sdk` and a daemon client would start a `yi acp`
or join a daemon from inside the kernel, a second root session with the kernel's home and keys.

The kernel's environment has no `yi_sdk` installed. To import it in a cell today, put a checkout's
source on the path first, in a cell of its own:
`import sys; sys.path.insert(0, "/path/to/yi/python/yi_sdk/src")`.

## Joining a running daemon

`yi.connect(socket)` returns a client of the `yi serve` daemon listening on `socket`. It never
starts a daemon: when nothing listens it raises `yi.Failed` saying `start one with yi serve --socket
<path>`. With no argument, `connect()` joins the daemon the person at this machine uses
(`$HOME/.yi/daemon.sock`, the binary's own default), and a program doing so acts on that person's
real sessions. The daemon's surface hangs off the client, `connect(socket).session(...)` and
`.sessions()`; the module's `yi.session()` stays private after a `connect()`. The protocol core and
both twins are the ones a private session uses; only the stream differs, a unix socket in place of
a child's stdio.

A turn ends at the record naming its own prompt, so a program can prompt a session it joined
beside the person in it, and several programs can prompt one session at once. Plain prompts that
arrive while a run is in flight can share that run, and then share its answer and record: each of
their `Answer`s holds the run's last text, its `final` and the whole run's `usage`, so summing them
counts that run more than once, and `stats()` is the total. A schema prompt always gets a run of
its own, so its answer is its own. One `Session` still runs
one turn at a time: a second `start()` waits for the first's answer.

| Verb | A session this client created (`session(cwd=...)`) | A session it joined (`session(id)`) |
|---|---|---|
| `prompt`, `start` | yes | yes |
| `Turn.steer`, `Turn.cancel` | its own turn, once that turn's prompt has started; `Failed`, sending nothing, while it waits behind another run | the same |
| `Session.steer`, `Session.cancel` | its own running turn, as on a private session | its own running turn, else the run in flight, whoever started it |
| `queue` | yes | yes |
| `events()`, `pending()`, `stats()` | yes; `events(since=)` replays to this client alone | the same |
| `approve=` | a function judges only asks raised in this program's own runs; a mode word sets the session's mode | a function, as on a created session; a mode word is `NotYet` |
| `model=`, `thinking=` | set the session's model and thinking level | `NotYet`: they would change the person's session |
| `on_ask=` | as on a private session | the same |
| `close()` | detaches; the session, its worker and any run go on | the same |

| Verb | Returns | What it does |
|---|---|---|
| `Daemon.sessions()` | list of `SessionInfo` | the daemon's `session/list`: `id`, `name`, `cwd`, `state` (its last state update), `attached`, `unseen` (transitions made with no client attached), `pinned` |
| `Daemon.session(id)` | `Session` | join a live or stored session by id, or by its exact listed `name`; a name several sessions share raises `Failed` listing them. The daemon lists a session under its first prompt's words until Yi names it, so a name can change |
| `Daemon.session(cwd=...)` | `Session` | create a session there; `cwd=` with an id raises `ValueError`, since a joined session keeps its own directory |
| `Session.events()` | events | every event of every run on the session from the call on, any client's; it ends only when the stream does, so leave it with `break` |
| `Session.pending()` | tuple of `ToolCall` | this session's asks no client has answered (`_yi/pending`); `tool` and `args` are filled when this client saw the call start. A private session answers each ask as it comes, so it has none |

Another client may join any session and prompt it. A prompt sent with `start()` waiting behind a
run that is then cancelled stays queued until something starts the session's next run, which may be
never (one sent with `queue()` is dropped by the cancel and ends `dropped`): `result()`
waits for it, and `result(timeout=...)` says so in its `TimeoutError` (a binary that sends no record
reads the cancel as `dropped`). The wire also says nothing to a waiting turn when the daemon's worker
for the session dies, or when another client closes the session while its run is in flight (a prompt
still queued then ends `dropped`); `timeout=` is the way out of those. When the daemon closes the connection (it stopped, or it dropped a client more than 4096
lines behind, as it does to one that stops reading), every wait raises `Failed` saying so.

Every daemon example takes the socket as its first argument and prints its usage without one.

### Launch words on a daemon session

`Daemon.session(cwd=...)` takes a private session's launch words: `scope=`, `deny_write=`,
`deny_read=`, `deny_url=`, `allow=`, `name=`, `tokens=`, `deadline_s=`, `system=`, `here=` and
`isolation=` (`"none"` or `"worktree"`; a container is refused, below). They ride the new session's `session/new` as
`_meta.yi.launch`, and the daemon's worker, which serves every session of that directory, gives
them to that one session: a session another client opens in the same worker gets none of them.
Each is read by the code that reads its `yi acp` flag, and a word the worker cannot hold refuses
the `session/new` before any session exists: a wall it cannot launch raises `yi.WallRefused`, and
a word of the wrong shape, one the worker does not know, an absolute or climbing scope,
`here=True` with `isolation="worktree"`, a name another session holds, or a `scope=` that is not
inside the worker's own `--scope` (words only narrow) raises `yi.Failed`. So does a word past its
cap, named with its value: at most 64 entries in each list word (`LAUNCH_LIST_MAX`), 1,024 bytes in
each entry (`LAUNCH_ENTRY_BYTES_MAX`), 32,768 bytes of `system=` (`LAUNCH_SYSTEM_BYTES_MAX`), and a
name of at most 48 characters. A `session/new` whose `_meta.yi` does not read whole (a field of
the wrong type beside the words), or that names any key twice, is refused naming the field rather
than read as one without words; `session/resume`, `session/prompt` and `_yi/queue` refuse a
`_meta.yi` that does not read whole the same way.

```python
with yi.connect(sys.argv[1]).session(cwd=".", deny_read=".env", scope="docs/**", system="Be terse.") as s:
    s.prompt("Tidy the docs.")
```

Every client that joins the session meets its narrowing. The session journals its wall, its scope,
its token limit and its deadline (as the instant it runs out) before `session/new` answers, on a
private `yi acp` as on a daemon. A word and the host's own flag beside it (`yi acp --tokens` or
`--deadline`) hold as the smaller, and the journal records that one. Three rules then hold. A rebuild no client asked for (a worker swap, a daemon restart, a worker reloading
an idle session) keeps both limits exactly: the same instant, and the budget with the replies
stored since it was set counted. A launcher's reopen (`yi ask --continue` or `--session`, `yi acp
--session`, `yi.session(id)`) runs with the deadline it gives, or none, never one a past launch
set; it keeps the session's token budget, stored replies counted, unless it gives its own
`tokens=` (`--tokens`), which is a fresh count for that launch, as before budgets were journaled,
that no rebuild inside the launch starts again; a fork inherits the session's budget and the replies
spent before its fork point; and a spent budget's refusal says to reopen with `--tokens N` (`tokens=N`) to give it more. The
narrowing words are kept on every reopen and never widened. The other words are that worker's for its
life: a worker started again (the daemon restarted, or the root's worker replaced) reopens the
session with its narrowing, its limits and its name and without `allow=`, `system=` or the lane
choice, as a private session reopened by a new process keeps only what it journaled. `system=` is
the session's from its creation and is not yet recorded with it (apex/yi#2469). A reopen
(`session/resume`) carrying launch words is refused: they name a new session.

`allow=` widens what runs unasked; a daemon session takes it because any client of the daemon may
already set the session it opened to `yolo`, which allows every call that a rule could.

A daemon that predates these words opens the session without them. The SDK then deletes that
session and raises `yi.Failed` naming the words, the binary's version and the session's id (`deny_read:
this yi (<version>) opened session <id> without them: it ignores `_meta.yi.launch` …; the session
was deleted`), so a program never holds a session wider than it asked for. When that delete fails
too, the error says so instead: the session still exists WITHOUT the words, and it names
`yi sessions rm <id>` to remove it. Such a session holds no prompt, so no title finds it by name,
and a daemon client's `last=True` opens a new session rather than reopening it.

### List the daemon's sessions (`examples/daemon_list.py`)

```python
for row in yi.connect(sys.argv[1]).sessions():  # a running `yi serve`; yi-sdk never starts one
    print(row.state, row.attached, row.cwd)
```

### The daemon outlives the script (`examples/daemon_outlives.py`, use case 14)

```python
s = yi.connect(sys.argv[1]).session(cwd=".")    # a new session here, held by the daemon
s.start("Triage the issues opened since yesterday.")
s.close()                                       # leaves; the run goes on without this script
print(s.id)
```

The run finishes in the daemon after the script exits, and a later program can watch the session
by that id. Work that wakes the session with no script running is armed before `close()`:
`s.subscribe("clock://every 1h", {"label": "triage"})` or `s.watch(probe, every="10m")` leaves a job
the session keeps, as the table under Children says, and a later program stops it with
`unsubscribe` or `cancel_watcher`. `s.heartbeat("--every 10m check on the build")` wakes it the same
way with no script running.

### Watch and nudge a session a person is in (`examples/daemon_attach.py`, use case 19)

```python
with yi.connect(sys.argv[1]).session(sys.argv[2]) as s:    # a session a person is in
    s.steer("Keep it under 200 words.")         # nudges the person's run in flight
    for event in s.events():                    # every run's events from now on, anyone's
        if isinstance(event, yi.Text):
            print(event.delta)
        if isinstance(event, yi.AgentEvent.AgentEnd):
            break
```

`steer` and `cancel` act on the person's run, and the program reads every event.

### Prompt a session a person is in (`examples/daemon_prompt.py`)

```python
with yi.connect(sys.argv[1]).session(sys.argv[2]) as s:    # a session a person is in
    a = s.prompt("Summarise what changed so far.")  # ends at the record naming this prompt
    print(a, a.final)
```

### Approvals on a session the program created (`examples/daemon_approve.py`)

```python
def touch_only(call):
    return call.tool == "bash" and call.args["command"].startswith("touch ")

# A session this program creates: touch_only judges only the asks of this program's own runs.
with yi.connect(sys.argv[1]).session(cwd=".", approve=touch_only) as s:
    print(s.prompt("run touch notes.txt"))
```

The daemon sends every ask to every attached client and takes the first answer. A program
answers only an ask raised by a call in a run its own prompt started: a function's `ALLOW`,
`ALWAYS` or `True` allows it, `DENY` or `False` refuses it and lists it in `answer.denied`, and
`None` or an exception sends nothing, leaving the ask for whoever else is attached (the exception
is re-raised). With no function, its own run's asks are refused and listed, as on a private
session. Every other ask, the person's, a child's, one pending from before it joined, gets
nothing from the program, and a refusal another client made never appears in its `Answer`. As
on a private session, a function puts the session in Yi's `ask` mode; `approve="ask"` with no
function raises `ValueError` at the call, since nothing would answer. A mode, model or thinking
level set on a created session outlasts `close()`.

## Options

`model=` (`"provider/id"` or a `testing.faux` model), `thinking=`, `cwd=`, `here=`
(work in this directory, not a lane), `isolation=` (where the root works, below), `system=` (extra system text), `approve=`, `on_ask=`,
`tools=` (`@yi.tool` functions), `session_dir=` (where the session's files are written, `--session-dir`),
`deadline_s=` (the session's wall clock in seconds from its launch, `--deadline`, which Yi counts down to the
model and enforces; under 1 second raises `ValueError`), `unattended=True` (`--headless`: the session is built as
headless `yi ask` builds one, for nobody to attend: Yi's unattended system text, a question the model asks
answered with its own default so the turn goes on instead of ending `asked`, and no command moved to the
background after 60 s), and on the module functions `home=`, `bin=` and `env=` (a `Yi` for that one call). One `yi acp` process holds one
root session, so these launch flags are that session's own; `--system` was checked to reach an
ACP session's system text. A daemon session takes them on its `session/new` instead (see
[Launch words on a daemon session](#launch-words-on-a-daemon-session)), except `session_dir=` and
`unattended=`, which raise `NotYet` there, and so does a `testing.faux` model, since `yi serve` refuses `--faux`.

Where the root works is `here=` and `isolation=` together (`examples/isolation.py`), passed as `--here` and `--isolation`,
which `yi ask` takes too and means the same. `isolation=` is the word a child takes from
`Session.run`; for a root it names the same places:

| `here=` | `isolation=` | The root works in |
|---|---|---|
| unset | unset | a lane, a git worktree of its own under `~/.yi/lanes`, when `lanes.enabled` is not `false` and the directory is in a repository; else this directory. A `testing.faux` model works in this directory unless a lane is asked for. In a repository whose git folder is not the `.git` of a work tree around it (a submodule, a `--separate-git-dir` or linked `.git`, a bare repository) no lane can be claimed, so the session works in this directory and `yi` says so in one `note:` line on stderr |
| `True` | unset or `"none"` | this directory |
| unset | `"none"` | this directory, as `here=True` |
| unset | `"worktree"` | a lane, even with `lanes.enabled: false` in config and with a `testing.faux` model; outside a repository the session does not open (`Failed`, `yi ask` exits 1: `--isolation worktree: <dir> is in no git repository`), nor in a repository with no commit yet (`<dir> has no commit yet, and a lane starts from one`) or one whose git folder is not the `.git` of a work tree around it (`… so no lane can be claimed for it: work here (--here, or --isolation none)`) |
| `True` | `"worktree"` | refused at launch, exit 2, no model call: `--isolation worktree: --here works in this directory and claims no lane; give one` |
| unset | `"container:<image>"` | a lane, as `"worktree"`, with every command the session starts run in one container of the image over it (see below) |
| `True` | `"container:<image>"` | refused at launch, exit 2, no model call: `--isolation container:<image>: a container runs over a lane, and --here works in this directory; give one` |

`isolation="container:<image>"` (`--isolation container:<image>`) starts one container of the image
over the session's lane, the lane mounted at its own path with its git folders read-only, and runs
every command the session starts in it: `bash`, a todo, goal or `check=` check, a `spec` check,
and a cell's `bash()` job. Every child runs its commands in a container too: one started with no
isolation shares the root's, one asked for `"worktree"` gets its own container of the same image,
and one asked for another image gets that image. A missing image is pulled once, with a notice on
stderr; a machine without docker refuses at launch (`Failed`, exit 1, `container: …`). The
container is removed when the session closes, before its lane is settled, and a root that died
with one running has it removed by the next session that claims that slot. The session's journal
holds the image, so `yi.session(id)` or `--session` reopens it in a container of the same image,
and a reopen asking for another place (`here=True`, `"none"`, `"worktree"`, another image) is
refused naming it. Its limits: the kernel stays on this machine under the session's sandbox, so
Python a cell runs itself (not through `bash()`) runs here; `deny_write=`, `deny_read=`,
`deny_url=` and `scope=` are refused at launch, exit 2, since nothing in the container enforces
them; and a command in the container has the image's network. Lent tools, user programs, MCP and
the browser run on this machine, as in any session. A container is an environment (the image's
toolchain), not a wall: the session's sandbox does not reach inside it.

A lane is cut from `main` (or `origin/main`, else `HEAD`), not from this directory's uncommitted
work, and when the session closes Yi keeps whatever it left uncommitted there and says so on stderr
(`lane 0 kept: 1 uncommitted path in ~/.yi/lanes/…/0; `yi lanes reap 0` discards them`); `yi lanes`
lists them. A session in a lane works at the lane's top, even when launched from a folder of the
repository: launched from `sub/`, `write("x.txt")` lands at the lane's `x.txt`, not `sub/x.txt`.
Every wall and scope word below holds in a lane as it does here: a relative deny path or scope
glob names its place in the repository from the folder it was given in (`.env` from `sub/` is
`sub/.env`, `notes/**` is `sub/notes/**`), and each deny entry walls that place in the lane and
in the checkout, so a walled `.env` is unreadable by either path.

Where a session works is each process's own word, not part of the session: Yi records no place
with it. A reopen (`yi.session(id)`, `last=True`, `yi ask --continue`) works where its own
`here=` and `isolation=` say, so a session that worked in a lane and is reopened with
`isolation="none"` works in this directory from then on, and the lane keeps what it held.

```python
a = yi.ask("Draft the notes.", isolation="worktree")    # the checkout is untouched; the lane holds the draft
```

Four words only narrow what the session may do, each a string or a list of them passed as its
repeatable flag, which `yi ask` takes too and means the same:

```python
yi.ask("Fix the eval harness.", scope="evals/**", deny_write=["secrets"], deny_read=".env", deny_url="https://")
```

`scope=` (`--scope`) is a glob relative to the working tree: a write inside the tree that no
scope names is refused in every mode, `yolo` included. A tool's call is judged on its own words (a
`write` or `edit` path, a `grep` apply, a shell command's redirects). A scoped session's shell
commands, kernel cells and `check=` commands run only inside the sandbox, whatever the mode, an
allow rule or an approval says, and the sandbox holds the scope too: in the tree they write only
under a folder a glob names whole (`docs`, `docs/`, `docs/**`) that exists as a real directory,
reached through no link, when the command starts. A program that writes its own way (`python -c
"open('x', 'w')"`, `curl -o notes/x`) is refused elsewhere in the tree, and the refusal names the
scope. So a folder the scope names but that does not exist yet takes no shell write until the
session's `write` tool creates it. A kernel cell meets the folders as they stood when the kernel
started, so a folder made later takes no cell write until the kernel restarts; a kernel `bash()`
job, like a shell command, is judged as it starts. A glob naming no whole folder (`src/*.rs`), or a spelling the
write tool's check matches nothing with (`.`, `docs/..`), opens no folder to them; `**` names
everything, for the write tool and the shell alike, so the shell writes as with no scope. A
build's output folder in the tree (`target/`) takes no write unless a glob names it, and git's own
files are outside every scope, so a scoped shell runs `git status` and `git diff` but not `git
add` or `git commit`. Outside the tree the temporary folder takes writes, but the shared package
caches (cargo's registry, uv, npm, pnpm, pip, bun) are read-only, since a build on the host runs
what they hold: a scoped build cannot download a new dependency. On Linux a folder holding a
`deny_write` entry takes no new direct child down to that entry, as under any wall, and a tree
inside the temporary folder costs that folder its new direct children. One needing a credential
store is refused. A scope alone does not hold what runs on the host: a client's lent tool, a
program from `~/.yi/tools`, an MCP server and the browser run as without one; only a wall's
entries refuse them. With no sandbox to hold them (Linux without one, or `yolo`), a scoped
session runs no shell command and no kernel cell, as a walled one does, and a `check=` command
runs in the sandbox where one exists, `yolo` included. An
absolute glob is refused as `yi ask` refuses it, and since `yi acp` builds a session at its first
prompt, that turn ends `error` with `scope: "/abs/**" is not relative to the working directory`
and nothing runs.

`deny_write=`, `deny_read=` and `deny_url=` (`--deny-write`, `--deny-read`, `--deny-url`) wall
the session at launch: a path relative to the working directory or absolute (`deny_read` walls
reads and writes under it, `deny_write` writes), and a URL prefix with its scheme
(`https://walled.example`, or a Yi address such as `local://notes`). They are read by the same code
as the wall `rlm.run` gives a child, and they bind harder: every tool, host verb and child the
session starts meets the wall table, which refuses what cannot be checked. A deny path is a path,
never a glob. A path that does not exist yet is accepted and walled once it exists; one entry
per flag (`--deny-read a --deny-read b`), so a comma list that names no path is refused. A value
that starts with `-` takes the `=` form: `--deny-read=-notes`.

The wall is checked before the session starts, and a wall it cannot hold is refused then, with no
model call: `Session` and `ask` raise `yi.WallRefused` (a `Failed`) carrying `yi acp`'s reason, and
`yi ask` exits 2 with it on stderr. It is refused when:

- a `deny_read` entry is a file git already holds (tracked, in any commit, stash or reflog, or bytes
  git's store has): `git show` would read it past any wall. Untrack it and clear the store, as the
  message says, or wall it with `deny_write`;
- a `deny_read` folder holds more than 4,096 files, or git cannot answer about it;
- a URL entry's host is not plain ASCII (`bücher.example`, `walled%2Eexample`): write the `xn--` form.

Where it binds:

- `read`, `write`, `edit`, `grep` and fetches are refused before they run, naming the entry.
- Shell commands (`bash`, `ipython`, checks, `exec` jobs) run only inside the sandbox, with the
  wall in its profile, so `cat .env` or `echo x > docs/y` fail there. A `permissions.allow` rule
  or an approval never takes one out: a command that needs the network still runs inside, through
  the egress proxy that refuses a walled host, and one needing a credential store or driving this
  machine's desktop or browser is refused. With no sandbox, or with
  `approve="yolo"` (which runs commands outside it), the session runs no shell at all, and the
  model is told why. On Linux the sandbox holds files but not the network, so a session with a
  web `deny_url` entry runs no shell there either. Linux's sandbox can only grant, never deny a
  path inside a granted folder, so every folder from a writable root down to a `deny_read` or
  `deny_write` entry is granted one existing entry at a time: a contained command cannot create a
  new file or folder directly in any of them. `--deny-write src/a/b` stops new entries in the
  tree's root, in `src` and in `src/a`; a working tree under the temp folder costs that folder its
  direct creates too, so `mktemp` fails in a contained shell. Entries that existed stay writable
  inside. A shell call's grants are taken when it starts; the kernel and its `bash()` jobs keep
  the grants taken when the kernel booted, so a top-level folder made later stays unwritable to
  `ipython` for the rest of the session. Past 4,096 entries walked, the rest is not granted, and a
  refused write in a shell, a cell or a check says so. A `deny_write` entry inside `.git` is
  refused at launch there: git could create none of its working files, and git's hooks and config
  are already protected.
- A URL entry naming this machine (`localhost`, an address) leaves a contained command one loopback
  port, the egress proxy's; the proxy refuses a walled host by name and every address.
- Forks, worktree children and their merges carry the wall to their copies; the lane's push and
  fetch skip an origin the wall covers; the browser, MCP and container children are refused.

The session journals its wall and its scope, and a reopen (by id, by name, `last=True`,
`yi ask --continue`) keeps them: the words need not be given again. What a session holds is every
record it ever journaled, folded: the union of the deny entries and the narrowest scope any of them
set, entries as the launch gave them (resolved against the folder the launch ran in; a lane's copy
is derived again at each open, by the entry's place in the repository, never recorded) and the
scope relative to the repository's top. At each open every working copy of the repository is
judged and walled (the checkout, each lane slot, each fork tree and any other worktree git lists),
so a `deny_read` file any copy's index holds refuses the launch as the checkout's would. A reopen in a folder the held scope lies outside is refused, naming the
glob; one the held scope covers (a held `**` reopened in `sub/`) is granted that whole folder. A
scope given from a folder is refused, as from the top, when it is absolute or climbs out with `..`. A reopen walls
the held entries and any new ones, and once the wall is judged says on stderr what it kept that its
words did not name. The kept entries are judged again as at launch, so a `deny_read` file git has
come to hold since refuses the reopen with `yi.WallRefused`. So do a record that does not read,
records whose scopes do not nest, and a record with a field this build does not know (a newer Yi
set a narrowing this build cannot hold); each names its record. A reopen's `scope=` may only narrow: a glob the session holds, or one under it
(`notes/sub/**` under `notes/**`, a leading `./` ignored), is kept and journaled for the next
reopen; any other raises `yi.WallRefused`, naming it. The check is cautious and refuses some globs
that are in fact inside: one with a `..` part anywhere (braces included), one under a held glob
that is not a folder or `folder/**` (`src/*.rs` holds only itself and paths beneath its matches),
and any glob when the held one is `**`. A fork carries the narrowing in force when it is made,
whatever entry it forks at, and a rewind keeps it. There is no word that widens a session's
narrowing: it holds for the session's life, so to work wider start a new session. A mode that
cannot hold the narrowing (`yi rpc`, the TUI) refuses to reopen the session, naming what it would
drop; a daemon's workers are `yi acp` processes, so a session reopened through a daemon keeps it,
and the note saying what was kept goes to the worker's log, not to the client.

Limit: a Yi from before this change ignores the scope. Its own reopen of a scoped session runs
unscoped, and the record it writes carries no scope; the scope comes back only on the next open
by a build that has this change, which folds the earlier record back in.

An entry is walled at its place in every working copy of the repository, read off the disk each
time a call is gated or a contained command's profile is built, so a lane slot claimed or a child's
fork tree made after launch is walled for the tools and the shell, for both words, on a reopen and
in a fork, and a scope holds the same way at the session folder's place in each copy (apex/yi#2589).
Limit: the kernel's own profile is built once, when it boots. It walls every slot the lane pool can
hold, made or not, and each worktree that exists then; a worktree made later outside the pool is
walled for its `bash()` jobs, which build their profile as each starts, but not for a cell's own
file opens. Limit: a copy is judged against git's store only when a session opens, so a `deny_read`
file staged in another slot after that is refused at the next open, not before. Limit (Linux): a
folder holding a walled copy is granted child by child, so where the sandbox may write a copy, a new
direct child of that folder is refused until the next command's profile is built. The copies come
from git's own list (`<git dir>/worktrees`, a relative entry read from its own folder, a file such
as `.DS_Store` beside the entries skipped); a launch whose list cannot be read is refused, and so is
every call gated, command run, spec check run or kernel booted while it cannot be read, each naming
the list, and the next one after it reads again is walled. A launch asks git about each `deny_read`
path's history once for the whole repository and its index and bytes once per copy, four copies at
a time, and refuses the launch, naming how many copies it judged, if that runs past
`STORE_CHECK_SECS` (60 s), a bound each git run is given too. Cost: one `deny_read` entry present in
each copy of a 150-worktree repository adds about 1.4 s to a launch on an Apple M-series Mac. Limit (Linux): when a wall's copies put more than `grant.walk_max` (4,096)
entries in one folder the sandbox reads through, the rest of that folder is unreadable to a contained
command, every walled path still unread, and every shell result says so in a `[…]` row. Only
Linux's sandbox walks a folder this way, so the cut and its row exist on Linux alone.

The session directory is the host's: no write tool or contained command writes under it, whether
it is `~/.yi/sessions` or a `session_dir=` (`--session-dir`), named relative, absolute or through a link, by any of those spellings or its real path; a hard link made beforehand is not covered. A session
launched with another session directory does not know this one, so keep a walled session's
directory out of reach of sessions launched elsewhere: the default store is protected in every
session. A session a program creates on a daemon takes all four words for itself alone (see
[Launch words on a daemon session](#launch-words-on-a-daemon-session)).

What a launch wall does not stop: another name for a walled host (a second domain, a CNAME,
wildcard DNS, a name resolving to its address), since the proxy compares names; a walled site's
content fetched through an allowed one (a mirror, a cache, an archive); a local service named by
this machine's own host name; an ssh config alias for a walled origin; the person's own `/land`,
the trunk fetch a lane makes as the session starts, and hook commands, which are the person's; and a
kernel cell, the model's or one the program sends with `_yi/kernel_execute`, past the gate that judges
it: it runs in the walled kernel's sandbox, which on Linux leaves the network open.

A cell the program sends with `_yi/kernel_execute` is judged exactly as the model's own `ipython` call
is: the same mode, allow and gate rules, launch wall and scope, and the same ask, which comes to this
program's `approve=` as a `session/request_permission` about an `ipython` call (apex/yi#2518): a
`ToolCall` with `tool` `"ipython"` and `args` `{"code": ...}`. The request's `token` comes back on
that ask as `_meta.yi.cell`, and yi-sdk answers only the asks carrying a token it sent. yi-sdk has
no public verb that sends a cell. A rejected cell runs nothing and settles as failed with `Permission
denied: …`; `session/cancel` takes back a cell's open ask and ends it as cancelled. A cancel is per
session, not per cell or per client: on a daemon it stops every client's cells and the model's run. The host requests
a cell makes run as the model's cell's would, except `yi.tools` calls, which only the model's cell makes.
A cell can leave code in the kernel, a hook, a thread or a patched function, that later acts with
the model's authority, so send cells only to a session you would let the model run code in.

### Rules, a name and a token limit for the root

Three more launch words are `yi ask`'s and `yi acp`'s flags on the private session, read by the
same code as the config or the child's word they mirror. A word Yi refuses is refused at launch,
with no model call: `Session` and `ask` raise `yi.Failed` carrying `yi acp`'s reason, and `yi ask`
exits 2 with it on stderr. A session a program creates on a daemon takes all three for itself
alone (see [Launch words on a daemon session](#launch-words-on-a-daemon-session)).

`allow=` (`--allow`, `examples/allow.py`) is a rule or a list of them, each exactly a
`permissions.allow` entry: `TOOL PATTERN`, the pattern a glob over the call as Yi shows it, which
for a file tool is the tool and the path (`write docs/a.md`) and for a command its text. So a
write under `docs/` is `write write docs/**`, and a headless refusal prints the one entry that
would run that exact call. The session's rules are the config's plus these, for this process only.

```python
yi.ask("Tidy the docs.", allow=["write write docs/**", "bash git status*"])
```

A rule lets a call run that would have asked, as an approval would, and nothing more: a
configured deny rule, `scope=`'s check on the call, the launch wall and a protected path refuse it
first in every mode. In a session with a wall or a scope, a command a rule allows runs inside the
sandbox, even one that needs the network (through the egress proxy) or would otherwise be run
outside, and one needing a credential store is refused, as the two sections above say. With neither, a rule runs a command where
an approval would: in the sandbox, or outside it when it needs the network or a credential store. An entry with no space, a blank tool or pattern,
spaces around either, or a pattern that is not a glob, is refused (``--allow: "x" is not `TOOL
PATTERN` ``); a config file still accepts spaces around a part, as it always has, and such an entry
matches nothing. A tool name is not checked: a plugin's or an MCP server's tools are not known at
launch, so a misspelt tool name is accepted and matches nothing.

`name=` (`--name`, `examples/named.py`) stores a new session under a title, the same one Yi's own
titling writes and `session/list` lists, so `yi.session(name)` finds it from any later process and
Yi does not retitle it. A name is kept as given or refused: one line of single-spaced words, at
most 48 characters, no hidden characters, no quotes or marks around it, no trailing period, and
not shaped like a session id (which a reopen would read as one). A name another session stored for
this directory already lists under, Yi's title or its first prompt's words, is refused, naming that
session, since the name would then find neither. It names a new session only: with an id, a name or `last=True` it raises `ValueError`, and `yi ask
--continue --name` exits 2.

```python
yi.ask("Draft the release notes.", name="Release notes")
with yi.session("Release notes") as s:
    s.prompt("Add the fixes.")
```

`tokens=` (`--tokens`, `examples/tokens.py`) is a child's token lease for the root: a whole number,
1 or more. Each of the root's own replies adds its fresh tokens (input, cache writes and output,
not cache reads). A reply that brings the count to the limit or under it runs on. The reply that
passes it is judged by what it is: a finished answer (no tool calls) is kept, and that turn ends
`stop` with its text; a reply with tool calls ends the run before any of them runs, `lease_spent`.
Either way no model request is sent past the limit: a later request in the same run, or any later
prompt of the session, ends `lease_spent` without a model call. A `lease_spent` answer carries
`answer.error` naming the limit and the remedy (`reopen it with --tokens N`), and `yi ask` exits 4 with a `final` line of kind `lease_spent`.
A session opened through `yi acp` (a private session or a daemon one) journals its limit: a reopen
that names no `--tokens` keeps it, with the replies stored since it was set counted against it, and
a reopen that names one starts a fresh count at that limit, which may be larger. Children and Yi's
own side calls
(a title, a compaction) are not in it, since a child has its own lease. A budgeted child differs on
the finished answer: one whose last reply passes its lease ends failed (`lease_spent`) with that
reply's text kept as its preview.

```python
a = yi.ask("Survey the tree.", tokens=200_000)
print(a.final, a.error)
```

`testing.faux` takes a `"tokens"` key on a dict reply, the fresh tokens it reports, so a limit is
tested offline: `{"text": "done", "tokens": 600}`.

## The bot kit (`yi_sdk.kit`)

The forge bots' shared modules ship in the same wheel as `yi_sdk.kit`, outside the stable promise: any
release may change them. They need the standard library only, and `import yi_sdk` does not load them.

- `forge`: the bounded transport to a Forgejo forge through `fgj`. Every call names its timeout, and a
  call that did not answer is never read as an answer (`Unanswered`, `Unconfirmed`). For a bot's selfcheck,
  `sealed()` takes every switch a bot's job sets (`SWITCHES`) out of the environment and `fenced()` refuses any
  `fgj` call no stand-in answered (`Fenced`, listed in `FENCED`).
- `ledger`: the one writer and parser of the bots' record rows on a pull request, `<!-- yi-<kind>-meta k=v -->`.
- `gitrun`: the one bounded way to run git (`run`, `out`).
- `tape`: with `QUEUE_TAPE` naming a file inside a forge job (`GITHUB_ACTIONS=true`), `forge.fgj` and `gitrun.run`
  append each call and its answer to it, credentials scrubbed, never raising; `launch(fields)` adds a model launch
  and `ended(code)` the process's exit code. `Replay(path)` answers the same calls from it and runs nothing (`Untaped`).
- `shadow`: compares a bot's live writes with its program's on wire bytes: `differences(live, program)`, and
  `cells`, `field` and `verdict_of` for the report's rows.
- `table`: `Table(name, rows)`, a first-match table of named rules (`first(facts, off="")`) and its refute pass
  (`refute(check)` names each row whose switching off fails none of the caller's cases).

The bot scripts import the same files as top-level `forge`, `ledger` and `gitrun`; Python loads those apart from
`yi_sdk.kit.forge` and the rest, so `forge.Unanswered` is not `yi_sdk.kit.forge.Unanswered`. Use one of the two names per process.

Every record row on one pull request (`examples/kit_rows.py`; its test runs it over a stub transport):

```python
from yi_sdk.kit import forge, ledger

def rows(number, repo="apex/yi", transport=forge.api):
    page = lambda method, url, body: forge.listed(transport(method, url, body, timeout=30), f"#{number}'s comments")
    comments = forge.paged(page, f"repos/{repo}/issues/{number}/comments?x=1")
    return [row for comment in comments for row in ledger.found(comment["body"])]

for kind, fields in rows(2396):
    print(kind, fields)
```

## Not built yet

A word or verb whose door the wire lacks raises `yi.NotYet` naming the door; nothing is faked.

| Not yet | Raised for | Which stage |
|---|---|---|
| A root's role or partition | `role=`, `partition=` on a root | not planned: a child takes them, `Session.run(prompt, role=...)` |
| The kernel's `ask`, `fetch` and plan scheduler (`plan.run`) on a session | nothing: a session has no such method | not built: `_yi/host` offers no `ask` or `fetch`, and `plan.run` is the kernel's own loop in Python |
| A subscription to an installed adapter | `subscribe` with an adapter's address (`webhook://...`), refused by the host | not planned: an adapter runs on the host outside the sandbox |
| Changing a joined session's mode, model or thinking | `approve="auto"` and the other mode words, `model=`, `thinking=` | not planned: they would change the person's session |
| A daemon session's own session directory, an unattended one, or one on the stand-in model | `session_dir=`, `unattended=`, a `testing.faux` model with `connect()` | the daemon stores sessions where it does, its workers take no `--headless`, and `session/new` carries neither word; `yi serve` refuses `--faux` |
| A container daemon session | `isolation="container:<image>"` with `connect()` | not built: the daemon's worker claims no container for one session; the session's `session/new` refuses it too |
| Check loops on a daemon session | `check=` with `connect()` | not planned: the worker would run a client's command with the daemon's authority, outside its permission gate |
