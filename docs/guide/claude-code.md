# Claude Code compatibility

## Claude Code compatibility (experimental)

Yi reads some of what Claude Code writes, so work you already did there carries over. These
parts are experimental: they cover what is listed and skip the rest with a notice.

**Memories.** Yi's notes are the same shape as Claude Code's: markdown with `name`, `description`
and `type` in the frontmatter (Claude's `metadata: type:` form is read too), plus a `MEMORY.md`
index. At each session start Yi imports the working directory's Claude memories into this
repository's store and `~/.claude/memory` into the global one, tagged `source: claude`
(`memory.importClaude`, on by default). To copy another project's notes by hand:

```bash
yi memory import ~/.claude/projects/<project>/memory
```

It skips identical files, merges the index lines and keeps any frontmatter keys Yi does not know.
Yi also reads `CLAUDE.md` beside `AGENTS.md`, and skills from `.claude/skills`.

**Hooks.** Set `YI_CLAUDE_HOOKS=1` and Yi runs the `PreToolUse`, `PostToolUse` and
`PostToolUseFailure` command hooks from your Claude Code settings around every tool call:

```bash
YI_CLAUDE_HOOKS=1 yi
```

- **Where from.** Managed settings, `~/.claude/settings.json`, then `.claude/settings.json` and
  `.claude/settings.local.json` in the project.
- **Trust.** A project's hooks run only after `yi trust` approves their exact content, since a hook
  is a command outside the sandbox. An edit afterwards needs a new `yi trust`.
- **What a hook can do.** Exit 2 blocks the call; JSON on stdout can deny, ask or rewrite the
  input. A hook's allow answers only the question Yi would have asked you anyway: it never widens
  the sandbox or overrides a deny rule.
- **Not supported.** `http`, `prompt`, `agent` and `mcp_tool` handlers, and any event that is not
  a tool call, are skipped with one notice.

**Plugins.** Only a Claude Code plugin's hooks are read: list the plugin's install folder in
`YI_CLAUDE_HOOKS_FILES` and Yi loads its `hooks/hooks.json`. Yi has no loader for the rest of a
Claude plugin; its own plugins are the ones in [Plugins and skills](../../README.md#plugins-and-skills).

Design: [YI_DESIGN.md §7.9](../YI_DESIGN.md).
