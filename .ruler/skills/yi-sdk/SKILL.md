---
name: yi-sdk
description: Write a Python program that drives Yi with yi-sdk — ask, run, session, approvals, events, the aio twin, faux-model tests, the daemon, and what raises NotYet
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
    print(s.prompt("Now add rate limiting."), s.id)   # yi.session(s.id) or last=True resumes it later
```

An `Answer` is never raised away: every ending (`stop`, `error`, `length`, `cancelled`, `denied`,
`asked`, ...) is one `final` value. Only opening a session raises (`yi.Failed`).

## Approvals and questions

Fail closed: with no `approve`, every permission request is refused and listed in `answer.denied`.

```python
def cargo_only(call):                              # call.tool, call.args, call.title, call.child
    return call.tool != "bash" or call.args["command"].startswith("cargo ")

a = yi.ask("Clean up the build scripts.", approve=cargo_only)   # or "auto" (default), "ask", "yolo"
a = yi.ask("Upgrade the driver.", on_ask=lambda ask: ask.options[0].label)   # the model's questions
```

Return `yi.ALLOW`, `yi.ALWAYS`, `yi.DENY` or a bool. Without `on_ask` a question ends the turn
`asked` and the next `prompt` answers it.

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

A session you join by id can be watched (`events()`, `pending()`) and nudged (`steer`, `cancel`),
not prompted.

## NotYet

A word whose door the wire lacks raises `yi.NotYet` naming the issue; nothing is faked. Today:
`schema=`, `tools=`, `role=`, `partition=`, `allow=`, `scope=`, `deny_*=`, `check=`, `deadline_s=`,
`tokens=`, `isolation=`, `name=`, and on a joined daemon session `prompt`, `approve=`,
`on_ask=`, `model=`, `thinking=`. The table in `docs/sdk.md` is current; read it before reaching
past the five stable names. An older `yi` that does not speak ACP 2 fails at open with `yi.Failed`.
