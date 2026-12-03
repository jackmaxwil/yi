# How Yi works: the kernel, plans and subagents

## The kernel

Yi runs a real Jupyter kernel (IPython) for each session. The model's `ipython` tool sends it
cells, and the kernel keeps its variables, imports and open plans between cells, so a later cell
can use what an earlier one built. Yi speaks the Jupyter protocol itself, over ZeroMQ with signed
messages; there is no notebook server and no browser.

The kernel's Python code (`rlm` for subagents and `fetch`, `yi` for plans) is packed inside the
`yi` binary. On first use Yi unpacks it and builds a virtual environment with [uv](https://docs.astral.sh/uv/):

- **Where:** `~/.yi/kernel-venv-<hash>`. The hash covers the packaged code, so a new Yi build
  rebuilds the venv by itself the next time a kernel starts.
- **Which uv:** the one on your `PATH` or in `~/.local/bin`, else one under `~/.yi/uv/`. With
  neither, Yi uses a `python3` from 3.11 to 3.14 (3.15 cannot checkpoint the kernel), and failing that downloads a pinned uv and checks its sha256.
- **When:** the first `ipython` call, or at session open in the background (`kernel.prewarm`,
  on by default), so the first cell does not wait.
- **Override:** `YI_KERNEL_VENV` and `YI_KERNEL_PYTHON` point Yi at a venv or interpreter of yours.

The kernel runs inside the same sandbox as commands (Seatbelt on macOS, Landlock on Linux), and reaches Yi only through named
requests (`rlm.ask`, `Plan.create`, `fetch`). A cell is cut off after 600 seconds. Kernels start without waiting for a slot unless
`node.slots` in the config sets a limit; children are admitted while the machine has room.
Design: [YI_DESIGN.md §9](../YI_DESIGN.md).

## Plans

A plan is a to-do list the agent cannot fake. A todo can wait on other todos, and can carry a
contract: a check that has to pass before the todo counts as done.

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

An arrow means "after". The check under a todo is its contract: the agent says it is done, the
check runs on a copy of the tree, and only a pass closes the todo.

```text
pending ──start──▶ running ──done, check passes──▶ done
                      │   └───done, check fails──▶ refused, still running
                      │                           (the second: split it or rescope it;
                      │                            the third hands it to you)
                      ├────fail──▶ failed  ──retry──▶ pending
                      └───block──▶ blocked ──unblock─▶ pending
```

```python
plan = await Plan.create("port the parser to the new token type")
lexer = await plan.todo(key="lexer", label="new token type in the lexer",
                        delegate=Writer(accept=contract(cmd("cargo build", critical=True))))
parser = await plan.todo(key="parser", label="port the parser", after=["lexer"],
                         delegate=Writer(accept=contract(cmd("cargo test -p parser", critical=True))))
```

```console
$ yi todo                             # the newest todo list
$ yi why crates/cli/src/main.rs:42    # walk a line back to the words that asked for it
```

Every change to a plan is appended to a hash-chained journal in `.yi/plans/`, so a plan can be
replayed and not edited behind the agent's back. Design: [YI_DESIGN.md §13](../YI_DESIGN.md).

## Subagents

```python
answers = await asyncio.gather(*(rlm.ask("Can this function panic? Quote the line.", [url]) for url in urls))
h = await rlm.run("Port the parser to the new token type", role="worker", isolation="worktree")
result = await h.result(timeout=420)
```

A `reader` gets `read`, `grep` and three turns; a `worker` edits too; a `root` is a session.
`isolation="worktree"` gives a child a worktree. Design: [YI_DESIGN.md §11](../YI_DESIGN.md).
