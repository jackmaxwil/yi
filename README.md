# Yi

A coding agent in one Rust binary. The model works inside a live Python kernel, where it starts
helper agents with a function call and runs plans that close only when their checks pass.

![Three subagents asked from one kernel cell](docs/media/fanout.webp)

It runs on an API key, on a Claude, ChatGPT or Google subscription, or on a model served from your
own Mac. Use [Ghostty](https://ghostty.org), [Kitty](https://sw.kovidgoyal.net/kitty/) or another
terminal that supports the kitty graphics protocol.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/jackmaxwil/yi/main/scripts/install.sh | bash
yi --version
```

## Quick start

```bash
yi                                   # the console; --solo: one chat
yi login openrouter                  # paste a key at the prompt
yi setup                             # default model and permission mode
yi "what does this repo do?"         # one answer
```

## Three ways to use Yi

**In the terminal.** `yi` opens the console: chat, panes, a browser and settings in one window.
`yi --solo` is one chat and nothing else.

**Yi Desktop.** A native Mac app on the same sessions. It is not signed yet, so build it on a Mac
([Yi Desktop](docs/start/desktop.md)):

![Yi Desktop with code, a page, a diff and a chat](docs/media/desktop.webp)

```bash
cd desktop && just install           # Yi Desktop.app into ~/Applications
```

**From a program.** `yi ask` for a script or CI step, `yi acp` for an editor, and yi-sdk for Python:

```python
import yi_sdk as yi
print(yi.ask("What does this repository do?"))
```

yi-sdk needs Python 3.11 or newer, the standard library and the `yi` binary. Install it from a
checkout with `uv pip install ./python/yi_sdk`. [Automate Yi](#automate) has more.

## Sign in

```bash
yi login --list          # the providers you can sign in to
yi login openrouter      # an API key: paste it at the prompt, or pipe it on stdin
yi login claude          # your Claude Pro or Max subscription, in the browser
```

| you pay with | providers | how |
|---|---|---|
| an API key | `openrouter`, `openai`, `anthropic`, `google`, `lyber` | `yi login <name>`, or `<NAME>_API_KEY` |
| a subscription | `claude`, `openai-codex` (ChatGPT), `antigravity` (Gemini 4 on a Google account), `cursor` | `yi login <name>` signs in through the browser |
| your own server | any OpenAI or Anthropic compatible endpoint | `providers` in `~/.yi/config.json`; its models are found on first use |
| this Mac | Splash, llama.cpp, MLX | [Run models locally](#run-models-locally) |

`kimi` signs in with OAuth once you copy a [profile template](docs/examples/oauth-profile.json) to
`~/.yi/oauth/kimi.json`; [Sign in](docs/start/sign-in.md) has every provider. Keys and tokens are saved under `~/.yi/providers/tokens/` (mode 0600),
never in the config, and an `*_API_KEY` environment variable wins over a saved key.

## How Yi works

Every session has a real Jupyter kernel. The model runs Python cells there, the variables stay
between cells, and from a cell it reaches the rest of Yi:

```python
answers = await asyncio.gather(*(rlm.ask("Can this function panic? Quote the line.", [url]) for url in urls))
h = await rlm.run("Port the parser to the new token type", role="worker", isolation="worktree")
r = await yi.recipes.do("rotate() drops the last line when size is 0")
```

A plan is a to-do list the agent cannot fake. An arrow means "after", and the check under a todo
is its contract: it runs on a copy of the tree, and only a pass closes the todo.

```text
goal: port the parser to the new token type

  ┌──────────┐       ┌──────────┐       ┌──────────┐
  │  lexer   │──────▶│  parser  │──────▶│  tests   │
  │   done   │       │ running  │       │ pending  │
  └──────────┘       └──────────┘       └──────────┘
  cargo build        cargo test         cargo test
  passed             -p parser          --workspace
                     must exit 0        must exit 0
```

Once a session edits code, its todo list gains a "drive it live" step: the work does not close
until Yi has run the changed program and quoted what it printed.

| word | what it is |
|---|---|
| session | one conversation, saved as a file you can resume, fork or rewind |
| cell | Python the model runs in the session's kernel |
| subagent | a child session started from a cell: a reader answers, a worker edits, a supervisor splits a large job by area and delegates |
| plan, todo, contract | the steps, their order, and the check each must pass |
| recipe | one kernel call that does a whole job (fix, feature, sweep, bisect) in a copy of the tree |
| lane | the git worktree a session works in, so your checkout stays untouched |
| skill, plugin | instructions the model reads when a task fits; a pinned program Yi downloads and checks |

The kernel, plans and subagents in depth: [How Yi works](docs/guide/how-yi-works.md). Whole jobs
and large ones split by area: [Recipes and supervisors](docs/guide/recipes-and-supervisors.md).

## Safe by default

```bash
yi gate "rm -rf /"        # would this command run, and why
yi undo                   # put back the files the last turn changed
yi lanes                  # the worktrees sessions are working in
```

- **Modes.** `permissions.mode` is `ask`, `auto` (the default) or `yolo`. In `auto` commands run
  in a sandbox, Seatbelt on macOS and Landlock on Linux. `yi --noclip` runs commands unasked and
  outside the sandbox. It reads each command's text to stop mistakes such as deleting your home
  folder; it is not a security boundary, and a determined command can still read a key. Each session
  you open in that run gets the mode, one already going too, and keeps it after you quit, until you
  change it or Yi's server unloads the session (about ten idle minutes, or a restart). It then comes
  back in the server's own mode.
- **Never.** A call that names `.git` to destroy it, or a credential store, is refused in every mode
  but `yolo`, which drops these checks.
- **Lanes.** Each session edits its own git worktree, so two sessions on one repository never
  collide. `--here` works in your own checkout. Details: [docs/guide/lanes.md](docs/guide/lanes.md).

## Run models locally

On an Apple-silicon Mac, Yi installs an inference engine and serves it as a provider of its own:

```bash
yi local install splash
yi local start splash nokeepai/Inkling-2-Mini-Unbound-GGUF:v3.1-Q4_K_M
yi local status
```

Then pick `splash/<model>` in `/model`. Picking a local model starts its engine when nothing
serves it, and the first start downloads the model. The engines are `splash`, `llama-cpp` and `mlx`:
[Run models locally](docs/guide/local-models.md).

## Plugins and skills

A plugin is an outside program that Yi downloads, checks against a pinned sha256 and keeps in
`~/.yi/plugins/<name>/<version>/`. Yi uses only the pinned version, or else one already on your `PATH`.

```bash
yi plugin list                       # what exists, and what is installed
yi plugin add --all                  # ripwire, fast-decomp and chrome
yi plugin add agent-browser          # the ones that act on your machine come by name
yi plugin sync                       # bring installed plugins to this build's pin
yi plugin remove chrome
```

| plugin | version | what it gives the model |
|---|---|---|
| `ripwire` | 0.6.5 | a code map: the callers an edit breaks, a symbol's callers, the code a task touches; ships 16 skills |
| `fast-decomp` | 0.1.0 | a static decompiler for x86-64 PE and ELF programs, one function at a time |
| `chrome` | 155.0.8059.39 | Chrome for Testing's headless shell (about 100 MB), for the browser pane when you have no Chrome |
| `agent-browser` | 0.41.0 | a headless Chrome held in a sandbox: your Mac's apps unasked, the internet after one yes per session |
| `agent-desktop` | 1.0.2 | any Mac app, through its accessibility tree; asks once per app |
| `splash`, `llama-cpp`, `mlx` | 1.7.4, b12856, 0.32.2 | the local inference engines `yi local` starts |

`add --all` skips the programs that drive this machine and the engines. Pages and drawn visuals
run on Moli, a pinned headless browser Yi fetches and checks on first use.

A skill is a directory with a `SKILL.md`. Yi reads `.yi/skills`, `.agents/skills`, `.pi/skills` and
`.claude/skills` in the repository, then `~/.yi/skills`; the first skill with a name wins. Type
`$name` in a message to point the model at one.

```markdown
---
name: release
description: Cut a release of this repo
---
Run `just release`, then check the tag on the forge.
```

## Make it yours

`~/.yi/config.json` is the one config file. Strict: an unknown key is an error that names it.
Every key is in [YI_DESIGN.md §17.1](docs/YI_DESIGN.md).

```json
{
  "thinking": "medium",
  "permissions": { "mode": "auto" },
  "tui": { "pace": 100 },
  "rlm": { "maxDepth": 1 },
  "kernel": { "prewarm": true },
  "mcp": { "enabled": false },
  "lanes": { "enabled": true }
}
```

That is every default written out; an empty file does the same. `model` has no default, so
`yi setup` asks. `yi debug config` prints what Yi read, secrets redacted.

| key | default | meaning |
|---|---|---|
| `model`, `thinking` | none, `medium` | `provider/id`; `off` to `max` effort |
| `models.summarizer`, `.advisor` | main, off | compaction, titles; the model asked for a second opinion |
| `models.rewriter`, `.suggester` | off | restate your draft before it is sent; suggest the next prompt |
| `models.classifier` | off | TypeSafe's Jev through OpenRouter (`typesafe/jev-1.13`) as the permission and skill classifier; typed messages and judged commands leave the machine |
| `theme.dark`, `.light`, `.callColor`, `.resultColor` | built in, on, on | one of 104 shipped themes or `~/.yi/themes/<name>.json`; colour a tool call, and its result, or draw either grey |
| `permissions.mode`, `permissions.allow` | `auto`, none | `ask`, `auto` or `yolo`; calls that run unasked |
| `routing` | none | OpenRouter's `provider` object |
| `tui.pace` | 100 | reveal speed, percent |
| `rlm.maxDepth` | 1 | subagent nesting, 1 to 3 |
| `kernel.prewarm`, `mcp.enabled`, `lanes.enabled` | true, false, true | kernel at open; the MCP CLI; a worktree per root |
| `memory.importClaude`, `local.autoStart` | true, true | Claude Code memories at session start; start a local engine when picked |

| environment | for |
|---|---|
| `YI_PREFIX`, `YI_VERSION`, `YI_RELEASE_BASE` | install directory; the release it reads |
| `YI_KERNEL_VENV`, `YI_KERNEL_PYTHON`, `YI_BIN` | the kernel's venv; the `yi` it calls |
| `YI_TRACE` | a profiler trace |

[Every verb and flag](docs/reference/cli.md), [every config key](docs/reference/config.md) and
[every slash command](docs/reference/slash-commands.md) are rendered from the code. In a session, `/`
opens the commands: `/model`, `/queue`, `/compact`, `/mcp`, `/theme`.

- **Advice.** A second model judges a plan or a design when Yi, or you with `/advise`, ask it.
  [docs/guide/advisor.md](docs/guide/advisor.md)
- **Memory.** Short notes that outlive a session, one markdown file per fact.
  [docs/guide/memory.md](docs/guide/memory.md)
- **MCP servers.** Called from the shell or a cell, never held in the model's context; `/mcp`
  manages them. [docs/guide/mcp.md](docs/guide/mcp.md)
- **Claude Code.** Yi reads `CLAUDE.md`, `.claude/skills` and Claude's memories.
  [docs/guide/claude-code.md](docs/guide/claude-code.md)
- **Themes and helpers.** 104 themes, grey or coloured tool cards, the draft rewriter and the
  next-prompt suggester. [docs/guide/customize.md](docs/guide/customize.md)
- **When it goes wrong.** [docs/guide/troubleshooting.md](docs/guide/troubleshooting.md)

## Automate

```bash
git diff main | yi ask - --system "Review this diff for bugs. One line each."
yi ask --yolo --deadline 600 "fix the failing test"   # unattended, stopped after 10 minutes
yi ask --schema '{"type":"object"}' "list the risks as JSON" > risks.json
```

Exit codes: 0 an answer, 1 the run failed, 2 refused before starting, 3 the answer misses
`--schema`, 4 a tool was denied or a quota ran out. A denied call names the `permissions.allow` entry to add.

yi-sdk gives a program the same session a person has, its subagents included:

```python
import yi_sdk as yi

with yi.session() as s:
    kid = s.run("Summarise the README.", name="reader")
    print(kid.name, s.result("reader", timeout=60).text)
```

```bash
yi acp                    # ACP v2 on stdin and stdout, for an editor
yi serve                  # the daemon the console and Yi Desktop talk to
```

Scripting, `yi rpc`, ACP and work on a clock: [docs/guide/automate.md](docs/guide/automate.md).
The SDK: [docs/sdk.md](docs/sdk.md). Sessions are [Pi](https://github.com/earendil-works/pi) v4
JSONL files, byte for byte: [docs/guide/sessions.md](docs/guide/sessions.md).

## Architecture

```mermaid
flowchart TB
    you(["you"])

    subgraph surfaces["Surfaces"]
        direction LR
        tui["yi tui<br/>solo chat"]
        ask["yi ask · yi rpc<br/>one run, JSON out"]
        console["yi console<br/>workspace panes"]
        desktop["Yi Desktop<br/>Mac app"]
        sdk["yi-sdk<br/>Python"]
        daemon["yi serve · yi acp<br/>ACP v2 daemon"]
        console -- "ACP" --> daemon
        desktop -- "ACP" --> daemon
        sdk -- "ACP" --> daemon
    end

    subgraph runtime["yi-runtime: one AgentSession per session"]
        direction LR
        session["session<br/>JSONL on disk"]
        subagents["subagents<br/>mailbox"]
        plans["plans<br/>contracts"]
        lanes["lanes<br/>worktrees"]
        more["goals · schedule<br/>advice"]
    end

    loop["yi-loop<br/>one model turn"]
    ai["yi-ai<br/>providers, catalog"]
    tools["yi-tools<br/>read · grep · edit · bash · ipython"]
    perm["yi-permission<br/>allow · contain · ask · deny"]
    kernel["yi-kernel<br/>Jupyter client"]
    py[["Python kernel<br/>in ~/.yi/kernel-venv-&lt;hash&gt;<br/>rlm · yi"]]

    you --> tui & ask & console & desktop & sdk
    tui --> runtime
    ask --> runtime
    daemon --> runtime
    runtime --> loop & ai & tools & kernel
    loop --> tools
    tools --> perm
    tools -- "ipython cell" --> kernel
    kernel <--> py
    py -. "rlm.ask · rlm.run<br/>Plan.create" .-> runtime

    classDef core fill:#eef3ff,stroke:#5b7bd5,color:#1b2a55;
    classDef safe fill:#fff4e5,stroke:#d98a1f,color:#4a2f00;
    classDef pyc fill:#e9f7ef,stroke:#2e9e5b,color:#0f3d24;
    class loop,ai,tools,kernel,session,subagents,plans,lanes,more core;
    class perm safe;
    class py pyc;
```

Read it top down: a surface hands the user's words to the runtime, which runs model turns that call
tools. From a cell, `rlm.ask` and `rlm.run` reach back into the runtime (the dotted line) to start a
child session. Session, tool, kernel, URL, child, todo, plan, contract and lane compose every
feature ([YI_DESIGN.md §3](docs/YI_DESIGN.md)); crate rules are in [§2](docs/YI_DESIGN.md).

## Contributing

```bash
just check                            # fmt, clippy, the guardrails, the tests
```

A private forge is the source of truth; this is a read-only mirror of its `main`, and contributions
come by invitation ([CONTRIBUTING.md](CONTRIBUTING.md)).

## Develop and license

```bash
just dev                              # build and start yi
just test-quick                       # the workspace without its slowest tests
just build-dist                       # the release build
```

All documentation starts at [docs/README.md](docs/README.md). [YI_DESIGN.md](docs/YI_DESIGN.md) is
the law, [ARCHITECTURE.md](docs/ARCHITECTURE.md) the map.
Apache License 2.0 in `LICENSE`; copyright Jack Mazac and AiBridge LLC, in `NOTICE`. `vendor/` keeps its upstream licenses.
