# Slash commands

Rendered from `crates/tui/src/commands.rs` by `python3 scripts/guardrails/check_docs_reference.py --write`. Edit the source, then run it.

Type `/` in a chat to open the list, Tab to fill the highlighted command and Enter to run it. The same commands reach a session over ACP as `_yi/slash`.

| command | what it does |
|---|---|
| `/new` | start a session |
| `/undo` | restore the last turn's files |
| `/quit` | leave the session |
| `/tree` | open the entry tree |
| `/editor` | edit the draft in an editor |
| `/advise` | get a second opinion, on a question or the latest work |
| `/plan` | open a plan |
| `/plantree` | show the plan tree |
| `/goal` | set the session goal |
| `/agents` | show the agents |
| `/mcp` | manage MCP servers |
| `/plugins` | install and manage plugins |
| `/model` | choose a model |
| `/permissions` | show the permission mode |
| `/compact` | compact the session |
| `/sessions` | list sessions |
| `/pin` | pin or unpin this session atop every list |
| `/lanes` | show the lanes |
| `/land` | land the lane |
| `/discard` | discard the lane |
| `/heartbeat` | show the heartbeat |
| `/watch` | list, check, or cancel durable watchers |
| `/todo` | show the todo list |
| `/theme` | choose a theme |
| `/learn` | read a skill |
| `/queue` | run a message after this turn |
| `/quota` | show subscription quota and when it resets |
| `/recap` | say where the work stands and what comes next |
| `/host` | list machines boxes can start on, or pick one |
| `/update` | install the latest release and restart onto it |
| `/reload` | load this session, project or all of Yi again |
| `/local` | install, start, stop or remove a local inference engine |
