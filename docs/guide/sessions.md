# Session files

## Session files and Pi v4

Every session is a JSONL file in [Pi](https://github.com/earendil-works/pi)'s version 4 format, kept byte for byte: Yi's tests read
Pi-written session files and write each one back identical, so Yi and Pi tooling share one format.

```text
~/.yi/sessions/--Users-you-project--/1791853791323_01a132cf-085a-7edf-8ff8-31df959ccddc.jsonl
```

- **One line each.** Line 1 is the header with `"version": 4`; any other version is rejected.
  Every later line is one change: a message, a model or thinking-level change, a compaction, a
  branch summary, or a `custom` entry. Nothing is rewritten in place.
- **Branches.** A session is a tree. Forking or rewinding moves a named pointer (Pi calls it a
  lane; it is unrelated to Yi's [worktree lanes](lanes.md)) and never copies or deletes entries.
- **Yi's own data** lives in `custom` entries (checkpoints, todos, plan operations, mailbox
  messages) and in facts for the session's name, goal and plan. A reader that does not know them
  skips them, and Yi keeps them when it rewrites a file.
- **Unknown data survives.** Fields and entry types Yi does not know are carried through
  unchanged when it rewrites a file.
- **A torn write.** If the last line was cut off by a crash, Yi trims the file to its last whole
  line. Any other bad line fails the load and is named.

`yi rpc` speaks Pi's JSON-RPC protocol on stdio, and `.pi/skills` is read like any skills folder.
Design: [YI_DESIGN.md §4.1](../YI_DESIGN.md).
