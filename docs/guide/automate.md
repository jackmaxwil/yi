# Script, embed and automate Yi

## Embed, script and automate

Yi is one binary with no server to install, so a script, a CI job, an editor or another program
can all drive the same agent. Pick the way in by how much control you want:

| way in | for |
|---|---|
| `yi ask` | a script or CI step: a prompt in, an answer and an exit code out |
| `yi rpc` | a program that wants the live event stream, and to steer or stop a run |
| `yi acp`, `yi serve` | an editor, or several clients on one session ([ACP](automate.md#use-yi-with-acp)) |
| `rlm` and `Plan` in the kernel | the agent scripting itself: fan-out, plans that run code |
| `/heartbeat`, `yi mcp`, `yi tool import just` | work that starts on a clock, or reaches other systems |
| `~/.yi/sessions/*.jsonl` | analysis afterwards, in [Pi's v4 format](sessions.md) |

### Script it with `yi ask`

```bash
git diff main | yi ask - --system "Review this diff for bugs. One line each."   # prompt from stdin
yi ask --no-tools --thinking low "Name this function in snake_case: $(cat sketch.txt)"
yi ask --continue "now add a test for it"           # resume the newest session here
yi ask --yolo --deadline 600 "fix the failing test" # unattended, stopped after 10 minutes
```

`--json` prints every event as one JSON line, and `--no-deltas` leaves out the per-token ones:

```console
$ yi ask --json --no-deltas hello | jq -r .type | tr '\n' ' '
agent_start turn_start message_start message_end message_start message_end turn_end agent_end final
```

`--schema` makes the answer a checked contract: the output is the JSON and nothing else, or the
exit code says it was not. The exit codes are 0 an answer, 1 the run failed, 2 refused before
starting, 3 the answer misses `--schema`, 4 a tool was denied or a quota ran out:

```bash
yi ask --schema '{"type":"object"}' "list the risks as JSON" > risks.json
case $? in
  0) echo "risks.json written" ;;
  3) echo "the answer is not an object" ;;
  4) echo "a tool was denied, or a quota ran out" ;;
  *) echo "yi did not answer" ;;
esac
```

With no one to ask, a denied call exits 4 and its result names the exact `permissions.allow`
entry that would let that call run, so a CI job can be widened one line at a time. `--allow-write DIR`
makes a folder writable to commands, and `--confirm`, `--auto` and `--yolo` pick the permission mode.

`yi gate` runs the permission check without running the command, so a script can ask first:

```console
$ yi gate "rm -rf /"; echo "exit=$?"
auto: deny
  command targets a protected path (/); this is denied in every mode.
  destructive  rm -rf /
exit=1
```

### Embed it with `yi rpc`

`yi rpc` speaks Pi's JSON-RPC protocol on stdio: send a command as one JSON line, read events as
JSON lines. Commands include `prompt`, `steer` (redirect a run in flight), `follow_up` (queue the
next message) and `abort`. Any language that can start a process can embed Yi:

```python
import json, subprocess

agent = subprocess.Popen(["yi", "rpc", "--here"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
agent.stdin.write(json.dumps({"id": "1", "type": "prompt", "message": "list the TODOs in src/"}) + "\n")
agent.stdin.flush()

for line in agent.stdout:
    event = json.loads(line)
    if event["type"] == "message_update":
        delta = event["assistantMessageEvent"]
        if delta["type"] == "text_delta":
            print(delta["delta"], end="", flush=True)
    elif event["type"] == "agent_end":
        break
```

The first line back is `{"id":"1","type":"response","command":"prompt","success":true}`; after it
come the same events `yi ask --json` prints. For an editor, or when several clients share one
session, use [ACP](automate.md#use-yi-with-acp) instead.

### Automate it

- **Fan out from a cell.** `rlm.ask` and `rlm.run` start child agents from Python, so a script of
  the model's own runs many reviewers at once with `asyncio.gather` ([Subagents](how-yi-works.md#subagents)).
- **Plans that run code.** A todo declared with `run=` is an async function the kernel executes,
  and a todo with a contract only closes when its check passes ([Plans](how-yi-works.md#plans)).
- **Work on a clock.** `/heartbeat` wakes a session on a schedule: each tick adds a todo and the
  agent decides what to run. The default is every 5 minutes; a job can also wait on a command
  (`exec://`), a file (`file://`) or your own adapter, a program named `yi-adapter-<scheme>`
  that speaks JSON lines. `spend.alertUsd` and `spend.dayAlertUsd` warn when a session or the day
  crosses a dollar amount. `check.gate` names the project's own check command, the one a tree
  check with no command runs, and `check.gateBudgetS` how many seconds it may take. Yi runs
  it itself before it calls a change done. A question with a recommended option goes on with it
  after `ask.waitSecs`, 300 unless you set it; 0 always waits.
- **Your recipes as tools.** `yi tool import just` turns each recipe of the project's justfile
  into a tool the model can call, its arguments taken from the recipe's parameters.
- **Other systems.** [`yi mcp`](mcp.md) calls any MCP server from a script or a cell.
- **Many sessions at once.** Each session works in its own [lane](lanes.md), so parallel runs on one
  repository do not trip over each other.

## Use Yi with ACP

[ACP](https://agentclientprotocol.com), the Agent Client Protocol, lets an editor or another
program drive an agent over JSON-RPC. Yi speaks ACP version 2 through the upstream
`agent-client-protocol-schema` crate (1.17), with Yi's own methods under `_yi/`. A client that offers only
version 1 is refused at `initialize`.

```bash
yi acp                                # one worker on stdin and stdout
yi serve                              # a daemon on ~/.yi/daemon.sock that runs one worker per project
```

Point a client at the command `yi acp`; this is what a client sends:

```console
$ printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":2}}' | yi acp
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"<your yi version>"},"capabilities":{"session":{"delete":{}}},"authMethods":[]}}
```

- **Sessions.** `session/new` takes a `cwd` and answers a `sessionId` and the settings you can
  change (`model`, `mode`, `thought_level`) through `session/set_config_option`. In a git
  repository the session claims a [lane](lanes.md), so the repository needs a commit.
  `session/resume` and `session/list` bring earlier ones back.
- **A turn.** `session/prompt` sends text and `resource_link` blocks. The reply streams back as
  `session/update` notifications: message and thought chunks, tool calls, usage. A prompt sent to
  a busy session waits its turn; `session/cancel` stops the run.
- **Permissions.** When a tool needs a yes, Yi sends `session/request_permission` with
  `allow_once`, `allow_always` and `reject_once`; an edit carries its diff.
- **Yi's extras.** Everything beyond the standard rides in `_meta.yi` or in `_yi/...` methods:
  steering, rewinding, forking a session, plan and todo views, a kernel cell.
- **The daemon.** `yi serve` is what `yi console` talks to: sessions keep running while no client
  is attached, and any number of clients can attach to one.

Design and the full method table: [YI_DESIGN.md §17.2](../YI_DESIGN.md).
