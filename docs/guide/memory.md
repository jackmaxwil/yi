# Memory

## Memory

Memory is a folder of short notes that outlive a session: one markdown file per fact, so the
next session starts knowing what the last one learned. The model reads and writes them through
kernel functions; Yi checks and writes every file itself.

```bash
yi memory list                        # the notes of this repository and your global ones
yi memory search "release"            # ranked, by name, description and body
yi memory show release-steps
yi memory forget release-steps
```

```markdown
---
name: release-steps
description: how a release of this repo is cut
type: project
---
Run `just release`, then check the tag on the forge.
```

- **Two stores.** The repository's notes live in `~/.yi/projects/<repo>/memory/` and are shared by
  every worktree and lane of that repository; your global notes live in `~/.yi/memory/`. Each holds
  a `MEMORY.md` index you can edit by hand.
- **Four types.** `user`, `feedback`, `project` and `reference`.
- **What the model sees.** At session start the index (not the notes) is added to the prompt as
  untrusted text, at most 200 lines or 25,000 bytes per store. The model reads a note when it needs
  it with `memory.read(name)` or finds one with `memory.search("words")`.
- **Limits.** Only the main session keeps memory, not its subagents. A session may save three
  notes. A save that holds a key-shaped secret, or is over its size limits, is refused with the
  reason.
- **History.** Every change is appended to a hash-chained journal in the store. `yi memory check`
  lists notes that do not parse, and `yi memory rebuild` restores the notes from the journal.
- **Past sessions.** `compact.search("words")` in a kernel cell searches what you and Yi said in
  earlier sessions in this repository, using the same ranking.

Design: [docs/memory.md](../memory.md).
