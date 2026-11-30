# yi-sdk

`yi-sdk` (import `yi_sdk`) is a Python package for driving Yi from a program. It is standard
library only, Python 3.11 or newer, and lives in `python/yi_sdk/`. Each session it opens is a
private `yi acp` child process on stdio (ACP v2, newline-delimited JSON-RPC), so the binary it
finds — `bin=`, then `YI_BIN`, then `yi` on `PATH`, made absolute against the program's own
working directory and never the session's — is the whole server. This is version 0.1,
stages B and E of the design in apex/yi#2450: one root session at a time, its turns, its events
and the answer each turn ends with, and, through a running `yi serve`, sessions a program creates
there and sessions it joins to watch and nudge (see [Joining a running daemon](#joining-a-running-daemon)).

```python
import yi_sdk as yi
print(yi.ask("What does this repository do?"))
```

Every example below is a file under `python/yi_sdk/examples/`, and
`python_sdk::the_sdk_use_cases_and_every_example_run_on_the_built_binary` runs each one as a
program against the built binary on the stand-in model.

## Install

From the forge's package index (the registry for owner `apex`; the repository is private, so the index
asks for a login: your forge user name and a token with `read:package`):

```sh
uv pip install --index-url https://USER:TOKEN@git.example.invalid/api/packages/apex/pypi/simple yi-sdk
pip install --index-url https://USER:TOKEN@git.example.invalid/api/packages/apex/pypi/simple yi-sdk
```

From a checkout: `uv pip install ./python/yi_sdk`, or with no install, `PYTHONPATH=python/yi_sdk/src`.
Either way the program also needs the `yi` binary (`bin=`, `YI_BIN`, or `PATH`). Check an install with
`python -c "import yi_sdk; print(yi_sdk.__version__)"`.

A release is a tag `yi-sdk-v<version>`, which the `sdk-release` workflow builds and uploads; the tag must say
the version in `python/yi_sdk/pyproject.toml`, the one place the version is written (`yi_sdk.__version__`
reads it back). The binary's `v<version>` tags are a different series and start nothing here. Public PyPI is
not a target. The `yi-sdk` skill (`.ruler/skills/yi-sdk`) teaches an assistant to write programs with it.

## Stability and the binary

The SDK is 0.x. Only `ask`, `run`, `session`, `Session.prompt` and `Answer` are promised stable: a change
to them is a deliberate break, made with a minor version bump. Everything else (events, `connect()` and the
daemon surface, `testing`, `aio`, option words, the `Yi` class) may change in any release.

The SDK's version is its own and is not the binary's. 0.1 is built and tested against the `yi` of the
tree it is tagged from (0.1158.0 for 0.1.0); older binaries are not tested. At open it checks one thing,
that `yi acp` answers `initialize` with ACP protocol 2, and raises `Failed` otherwise. It does not compare
version numbers, so an older binary that speaks protocol 2 but lacks a method the SDK calls fails at that
call. To check up front: `with yi.session() as s: print(s.version)` prints the binary's reported version.

## The verbs

| Verb | Returns | What it does |
|---|---|---|
| `yi.ask(prompt, **options)` | `Answer` | `run(prompt).result()`, with the session closed after |
| `yi.run(prompt, **options)` | `Turn` | the same turn, handed back while it runs; its session closes when the turn ends |
| `yi.session(id=None, *, last=False, **options)` | `Session` | a root that stays: new, a stored one by id, or the newest in this directory |
| `Session.prompt(text)` | `Answer` | one turn on this session |
| `Session.start(text)` | `Turn` | one turn, handed back while it runs |
| `Session.steer(text)`, `Session.cancel()` | | steer the running turn, or cancel it |
| `Session.id`, `Session.version`, `Session.close()` | | the session id; the version the binary reported; reap the child (the `with` block does this) |
| `Turn` iteration, `Turn.text` | events, text deltas | the turn's typed events, or only its text |
| `Turn.steer(text)`, `Turn.cancel()`, `Turn.result()` | `Answer` | `result()` waits for the turn to end |
| `yi.Yi(home=None, bin=None)` | client | a hermetic home or a specific binary; the module functions use a default one |
| `yi.testing.faux(replies=[...])` | model | Yi's stand-in provider answering from a script: no key, no spend |
| `yi_sdk.aio` | | the same verbs with `await` |
| `yi.connect(socket=None)` | `Daemon` | a client of a running `yi serve`; see below |

`session/prompt` is answered when the prompt is queued, not when the turn ends, and a session can
run on its own (a background child's mail or a heartbeat wakes it). So a turn's events begin at
the `user_message` update carrying the message id its prompt's reply names, and it ends at the
next idle: a run ahead of the prompt, or one the session started itself, is never taken for it.

The child process leads its own process group: closing a session, leaving a turn early (a `break`,
an exception) or dropping the last handle reaps it, and a Ctrl-C reaches the program, which kills
the child and re-raises. When a session cannot open, the error carries the last lines the child
wrote to stderr.

### An answer

```python
print(yi.ask("What does this repository do?"))
```

`Answer` is a frozen record: `text`, `final`, `usage`, `cost`,
`session`, `denied`, `asked`. `str(answer)` is the text. `bool(answer)` is true only when `final`
is `stop`. `final` follows the run's own end: `stop`, `error` (the run failed), `length`, `guard` (Yi's loop guard stopped it), `drained`, `cancelled` (ended by
`cancel()`); then the SDK's own `denied` (an ask was refused), `asked` (the model asked a question
nobody answered) and `no_answer` (it stopped with no text); and, when another client shares the
session, `dropped` (the prompt waited behind another run that was cancelled, so it never ran) and
`shared` (another client's prompt arrived inside this turn's run: the answer holds the text up to
that point, never the other prompt's reply). Every ending makes one Answer and
nothing is raised after it.

`yi.Failed` is the one exception for a caller who wants one: `answer.require()` returns the
answer when `final` is `stop` and raises `Failed` otherwise, with the answer on `.answer` and how
it ended in the message. Opening a session raises it too, when `session/new` or
`session/resume` is refused (an unknown id), when no stored session exists for `last=True`, or when
the binary speaks an ACP protocol other than 2; and `Turn.steer`/`Turn.cancel` (and the session's)
raise it, sending nothing, once that turn has ended. An exception raised by your own `approve` or
`on_ask` is not wrapped: the ask it was answering is refused and recorded, the child is reaped, and
the exception propagates.

`usage` and `cost` are summed by the SDK over the turn's replies, children included: a child reports
its running total, so each is charged what grew since its last report in the session, its cost into
`cost` and its token count into `usage.total_tokens` (a child reports no input/output split). When
any reply reported no usage at all (`usage.unknown`, as a subscription login does), `cost` is
`None`, never a made-up 0. `last=True` picks the stored session with the newest `createdAt`.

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
are yielded; children are stage C.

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
```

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
refused without calling the function, and so is every ask from a child (`call.child` is its name):
`session/request_permission` carries no tool or arguments for a child's call.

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

## Joining a running daemon

`yi.connect(socket)` returns a client of the `yi serve` daemon listening on `socket`. It never
starts a daemon: when nothing listens it raises `yi.Failed` saying `start one with yi serve --socket
<path>`. With no argument, `connect()` joins the daemon the person at this machine uses
(`$HOME/.yi/daemon.sock`, the binary's own default), and a program doing so acts on that person's
real sessions. The daemon's surface hangs off the client, `connect(socket).session(...)` and
`.sessions()`; the module's `yi.session()` stays private after a `connect()`. The protocol core and
both twins are the ones a private session uses; only the stream differs, a unix socket in place of
a child's stdio.

On today's wire a prompt has no end record of its own (apex/yi#2460): the end of a run says
nothing about whose prompt it answered. So what a program may do depends on who made the session:

| Verb | A session this client created (`session(cwd=...)`) | A session it joined (`session(id)`) |
|---|---|---|
| `prompt`, `start` | yes | `NotYet` (apex/yi#2460) |
| `Turn.steer`, `Turn.cancel` | its own turn, once that turn's prompt has started; `Failed`, sending nothing, while it waits behind another run | no turn |
| `Session.steer`, `Session.cancel` | its own running turn, as on a private session | the run in flight, whoever started it: the person's |
| `events()`, `pending()` | yes | yes |
| `approve=` | a function judges only asks raised in this program's own runs; a mode word sets the session's mode | `NotYet` |
| `model=`, `thinking=` | set the session's model and thinking level | `NotYet`: they would change the person's session |
| `on_ask=` | as on a private session | `NotYet` (apex/yi#2460) |
| `close()` | detaches; the session, its worker and any run go on | the same |

| Verb | Returns | What it does |
|---|---|---|
| `Daemon.sessions()` | list of `SessionInfo` | the daemon's `session/list`: `id`, `name`, `cwd`, `state` (its last state update), `attached`, `unseen` (transitions made with no client attached), `pinned` |
| `Daemon.session(id)` | `Session` | join a live or stored session by id, or by its exact listed `name`; a name several sessions share raises `Failed` listing them. The daemon lists a session under its first prompt's words until Yi names it, so a name can change |
| `Daemon.session(cwd=...)` | `Session` | create a session there; `cwd=` with an id raises `ValueError`, since a joined session keeps its own directory |
| `Session.events()` | events | every event of every run on the session from the call on, any client's; it ends only when the stream does, so leave it with `break` |
| `Session.pending()` | tuple of `ToolCall` | this session's asks no client has answered (`_yi/pending`); `tool` and `args` are filled when this client saw the call start. A private session answers each ask as it comes, so it has none |

Even on a session the program created, another client may join and prompt. A `user_message` that
is not the program's own arriving inside its turn ends that turn `shared`, and a prompt waiting
behind a run that is then cancelled ends `dropped`; `result()` never waits on a run that will not
come. When the daemon closes the connection (it stopped, or it dropped a client more than 4096
lines behind, as it does to one that stops reading), every wait raises `Failed` saying so.

Every daemon example takes the socket as its first argument and prints its usage without one.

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
by that id. What use case 14 asks beyond this, `heartbeat` and `subscribe` waking a session with no
script running, are session verbs of stage C and are not built.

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

Use case 19 is watch and nudge today: `steer` and `cancel` act on the person's run, and the
program reads every event. Prompting beside the person waits on apex/yi#2460, a prompt's own end
record.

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
(work in this directory, not a lane), `system=` (extra system text), `approve=`, `on_ask=`, and on
the module functions `home=` and `bin=` (a `Yi` for that one call). One `yi acp` process holds one
root session, so these launch flags are that session's own; `--system` was checked to reach an
ACP session's system text. On a daemon session, see the section above; `system=` and `here=`
raise `NotYet` there, and so does a `testing.faux` model, since `yi serve` refuses `--faux`.

## Not built yet

A word or verb whose door the wire lacks raises `yi.NotYet` naming the door; nothing is faked.

| Not yet | Raised for | Which stage |
|---|---|---|
| Children, mail, plans, trees, watchers, memory on a session | `role=`, `partition=` | C (the host verbs opened to a client) |
| A typed answer: `schema=` taking a dataclass, a TypedDict, `list[...]` of one or a JSON schema dict, with a typed value on the `Answer` | `schema=` | apex/yi#2460: `yi acp` puts `--schema` in the session's system text but neither checks the reply nor hands back the checked value at turn end, and the SDK does not re-implement Yi's checker |
| Your Python functions as tools | `tools=` | D (`_meta.yi.tools` and `_yi/tool_call`) |
| Prompting, approving and answering questions on a joined session | `prompt`, `start`, `approve=`, `on_ask=` | apex/yi#2460: a prompt's own end record, without which a program cannot tell its run from the person's |
| Changing a joined session's mode, model or thinking | `approve="auto"` and the other mode words, `model=`, `thinking=` | not planned: they would change the person's session |
| System text on a daemon session | `system=` with `connect()` | apex/yi#2460: `yi serve` refuses `--system` and `session/new` takes none |
| The lane choice on a daemon session | `here=` with `connect()` | the daemon's workers take no `--here`; `lanes.enabled` in its config decides |
| Live session totals (`_yi/stats`) | | apex/yi#2460 |
| `events()` from a cursor | | `session/resume`'s `replayFrom` replays stored entries, not the event stream, so `events()` tails from now |
| `Answer.leftovers` (children and services still running) | | no turn-end record lists them (R3) |
| A private session by name (`yi.session("release-notes")`) | a name for `id` | `yi acp` lists stored sessions with no name to look up; through `connect()` the daemon's exact listed name works |
| Per-session rules, scope and the wall | `allow=`, `scope=`, `deny_write=`, `deny_read=`, `deny_url=` | R2 on `session/new` |
| Check loops, deadlines, token limits, isolation, names | `check=`, `deadline_s=`, `tokens=`, `isolation=`, `name=` | `yi ask` only today |
| The bot kit (`yi_sdk.kit`) | | F |

`queue` (input held for after the running turn) is not built: it waits on a turn-end record that
names its prompt (R3, apex/yi#2444), without which a queued prompt's answer cannot be told from the
running turn's. A second `start()` waits for the running turn's answer first.
