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

Yi does not run Claude Code's hooks or load the rest of a Claude Code plugin; its own plugins are
the ones in [Plugins and skills](../../README.md#plugins-and-skills).
