---
name: mcp
description: Manage MCP servers: the MCP settings tab, /mcp, yi mcp add and enable
match_phrases: |
  ask: add mcp server | add an mcp | mcp server | enable mcp | disable mcp
  ask: remove mcp server | mcp settings | mcp add | mcp command | connect mcp
  ask: connect to mcp server | mcp not connecting | mcp failed to start
  ask: mcp tools missing | mcp login | list mcp servers | set up mcp
  ask: configure mcp
near_miss: |
  Start the web server on port 8080.
  What does the acronym mean in this email?
  Restart the game server.
  Which tools do you have available?
---

# MCP servers

Servers come from `~/.yi/mcp.json`, `.mcp.json`, `.vscode/mcp.json` and `.cursor/mcp.json`, under `mcpServers` or `servers`. Only the first two are written by yi; a server from an editor's file is listed read-only with its file one press away.

Three surfaces run one core. The MCP tab of settings (console ← → to the MCP tab, desktop settings tab, solo TUI `/mcp`) lists rows and works them by key or mouse. `/mcp <verb>` runs a verb in chat. `yi mcp <verb>` runs it in bash. Reach for the tab to look, for the slash form to act from a chat, for bash to script.

## Verbs

`/mcp list | add <name> <url|command> | remove|enable|disable|login|logout|probe|restart <name>`

`yi mcp add <name> <url | command words | '{json}'> [--project]` writes `~/.yi/mcp.json` (or `./.mcp.json` with `--project`) and refuses a name already taken. `remove`, `enable`, `disable` take a name and edit the file that holds it. A disabled server (`"disabled": true`) is refused by `connect` with the enable command named. Writes keep the file's other keys and order and refuse if the file changed under them: run it again.

`yi mcp servers --json` prints `{name, source, path, transport, target, enabled, session, state, tools}` per server.

## Tab keys

`a` add, `x` remove (asks), `e` enable or disable, `p` probe, `r` restart, `l` login, `L` logout, `o` open the file, `t` flip `mcp.enabled`, `R` refresh, enter does the row's main action. A stdio add asks first, naming the command it would start. Rows show env key names never values, and a URL without its query.

## When it shows nothing

- `mcp.enabled` off: the list stays empty until `t` (or the Tools setting) turns it on.
- A server offers no remove or disable: it comes from an editor's file; edit it there.
- Auth reads unknown for an HTTP server never connected: probe it, then log in if it says login needed.
