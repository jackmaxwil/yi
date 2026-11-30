# yi-sdk

`yi-sdk` (import `yi_sdk`) is a Python package for driving Yi from a program. It is standard
library only, Python 3.11 or newer, and lives in `python/yi_sdk/`. Each session it opens is a
private `yi acp` child process on stdio (ACP v2, newline-delimited JSON-RPC), so the binary it
finds — `bin=`, then `YI_BIN`, then `yi` on `PATH`, made absolute against the program's own
working directory and never the session's — is the whole server. This is version 0.1,
stage B of the design in apex/yi#2450: one root session at a time, its turns, its events and
the answer each turn ends with.

```python
import yi_sdk as yi
print(yi.ask("What does this repository do?"))
```

Every example below is a file under `python/yi_sdk/examples/`, and
`python_sdk::the_sdk_use_cases_and_every_example_run_on_the_built_binary` runs each one as a
program against the built binary on the stand-in model.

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

`Answer` is a frozen record: `text`, `value` (from `schema=`), `final`, `usage`, `cost`,
`session`, `denied`, `asked`. `str(answer)` is the text. `bool(answer)` is true only when `final`
is `stop`. `final` follows the run's own end: `stop`, `error` (the run failed, or its reply broke
`schema=`), `length`, `guard` (Yi's loop guard stopped it), `drained`, `cancelled` (ended by
`cancel()`); then the SDK's own `denied` (an ask was refused), `asked` (the model asked a question
nobody answered) and `no_answer` (it stopped with no text). Every ending makes one Answer and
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

### A typed answer (`examples/typed.py`)

```python
@dataclass
class Risk:
    file: str
    line: int
    why: str

for r in yi.ask("List the three riskiest functions.", schema=list[Risk]).value:
    print(r.file, r.line, r.why)
```

`schema=` takes a dataclass, a TypedDict, `list[...]` of one, or a JSON schema dict. The schema
is derived with the standard library and passed as `yi acp --schema`, which puts the instruction
in the session's system text. Over ACP nothing checks the reply (only `yi ask` does), so the SDK
finds the JSON in the reply and checks it with the subset Yi's own validator implements (`type`,
`properties`, `required`, `items`, `enum`); a reply that fails ends `error` with `value` None. An
`Optional` field becomes `anyOf` with `null`, which the SDK checks; other keywords (`minimum`,
`pattern`, …) in a schema dict are ignored, as Yi ignores them.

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

## Options

`schema=`, `model=` (`"provider/id"` or a `testing.faux` model), `thinking=`, `cwd=`, `here=`
(work in this directory, not a lane), `system=` (extra system text), `approve=`, `on_ask=`, and on
the module functions `home=` and `bin=` (a `Yi` for that one call). One `yi acp` process holds one
root session, so these launch flags are that session's own; `--system` and `--schema` were
checked to reach an ACP session's system text.

## Not built yet

A word or verb whose door the wire lacks raises `yi.NotYet` naming the door; nothing is faked.

| Not yet | Raised for | Which stage |
|---|---|---|
| Children, mail, plans, trees, watchers, memory on a session | `role=`, `partition=` | C (the host verbs opened to a client) |
| Your Python functions as tools | `tools=` | D (`_meta.yi.tools` and `_yi/tool_call`) |
| Attaching to `yi serve`, live session totals, `yi.stats` | | E |
| `Answer.leftovers` (children and services still running) | | no turn-end record lists them (R3) |
| A session by name (`yi.session("release-notes")`) | a name for `id` | `session/resume` takes an id, and `session/list` has titles, not names |
| Per-session rules, scope and the wall | `allow=`, `scope=`, `deny_write=`, `deny_read=`, `deny_url=` | R2 on `session/new` |
| Check loops, deadlines, token limits, isolation, names | `check=`, `deadline_s=`, `tokens=`, `isolation=`, `name=` | `yi ask` only today |
| The bot kit (`yi_sdk.kit`) | | F |
| A package index release and the skill | | G |

`Session.queue(text)` (input held for after the running turn) raises `NotYet`: it waits on a
turn-end record that names its prompt (R3, apex/yi#2444), without which a queued prompt's answer
cannot be told from the running turn's. A second `start()` waits for the running turn's answer
first.
