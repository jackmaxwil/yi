# MCP servers

## MCP servers

MCP is a command-line tool in Yi, not a tool the model carries. A model that held every tool
definition of every server would spend its context on them; instead it finds a tool with `grep`
and calls it from the shell or from a kernel cell. Nothing stays running: each `yi mcp` command
connects, runs and exits.

Turn it on, and name your servers in `~/.yi/mcp.json`, `.mcp.json`, `.vscode/mcp.json` or
`.cursor/mcp.json` (a `mcpServers` object, as those editors write it):

```json
{ "mcp": { "enabled": true } }
```

```bash
yi mcp connect github @gh             # connect the entry "github", and name the session @gh
yi mcp @gh tools-list
yi mcp @gh tools-call search_issues query:="panic" --json
yi mcp grep "issue"                   # find a tool across every connected server
yi mcp login https://mcp.example.com/mcp   # OAuth in the browser; tokens go to the OS keychain
```

- **Connect.** A server is an entry name, a `file:entry` pair, a config path, or a URL.
  A command-based (stdio) server starts in `~/.yi`, outside the sandbox's writable folders, so its
  command must be an absolute path or on `PATH`.
- **From a cell.** `rlm.mcp.list_tools`, `rlm.mcp.call_tool`, `rlm.mcp.reload` and `rlm.mcp.close`
  run the same commands, so the kernel never holds a socket or a token.
- **Manage.** `/mcp` in a session, or the MCP tab in settings, lists the servers with their state and
  probes, logs in, enables or disables one. `yi mcp add`, `remove`, `enable` and `disable` write the config.
- **Tokens.** `mcp.tokenStore` is `keychain` or `file`.
- **Exit codes.** 0 ok, 1 a `grep` with no match, 2 bad usage, 3 the server failed.

`yi mcp help --skill` prints the guide Yi gives the model. Design: [YI_DESIGN.md §7.6](../YI_DESIGN.md).
