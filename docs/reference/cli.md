# Command line

Rendered from `crates/cli/src/commands.rs` by `python3 scripts/guardrails/check_docs_reference.py --write`. Edit the source, then run it.

`yi <words>` with no verb asks the model; bare `yi` on a terminal opens the console. `yi --help` prints these tables, and `yi <verb>` with a wrong word prints that verb's usage.

| verb | what it does |
|---|---|
| `yi ask` | run one turn and print the answer |
| `yi rpc` | speak the Pi JSON-RPC protocol on stdio |
| `yi acp` | speak ACP v2 on stdio |
| `yi undo` | restore the files the last turn changed |
| `yi lanes` | list the lane slots, reap one, or unlock this work tree's git index |
| `yi trust` | trust this repository, or list or revoke |
| `yi gate` | say whether a command would run, and why |
| `yi fetch` | resolve one URL through the wall |
| `yi lsp` | read language-server status, navigation and diagnostics |
| `yi catalog` | show or refresh the model catalog |
| `yi models` | suggest models per role from OpenRouter benchmarks |
| `yi doctor` | check session invariants, --fix repairs |
| `yi gc` | preview the retention sweep, --fix runs it |
| `yi debug` | info, paths, config, profile, trace, select, report |
| `yi why` | trace a line or a todo back to its goal |
| `yi plan` | plan ops as the owner |
| `yi todo` | print the newest todo list |
| `yi watch` | list, inspect, probe, or cancel durable watchers |
| `yi memory` | list, search, import or forget memories |
| `yi secret` | add, list or remove a stored secret |
| `yi sessions` | list, show, or remove stored sessions |
| `yi kill` | stop a session, or the daemon when no session is named |
| `yi stop` | the same as yi kill |
| `yi ps` | what yi is running, and the command that stops each row |
| `yi status` | the same as yi ps |
| `yi stats` | tools and tokens of a session, or a rollup |
| `yi serve` | run the session daemon |
| `yi attach` | carry stdin and stdout to the daemon on this machine, for ssh |
| `yi host` | pair with a host by its code, forget it, connect to it, or write its yi-host file |
| `yi relay` | join paired hosts and laptops by rendezvous id; holds no keys |
| `yi worker` | swap a running worker, or the whole server, for a fresh binary |
| `yi bind` | bind this checkout to the machine its sessions live on |
| `yi console` | open the workspace shell |
| `yi tui` | open the solo terminal UI |
| `yi version` | print the version |
| `yi daemon` | put a daemon on a machine over ssh, upgrade, show or remove it; on a host, show a pairing code or the relay status, or unpair a client |
| `yi update` | replace this install from the latest release |
| `yi plugin` | list, add, remove or sync pinned programs |
| `yi local` | install, start, stop or remove a local inference engine |
| `yi login` | store a provider credential |
| `yi logout` | remove a provider credential |
| `yi setup` | choose a model and a permission mode |
| `yi mcp` | one-shot MCP client calls, under mcp.enabled |
| `yi tool` | import a project's just recipes as exec tools |

| flag | what it does |
|---|---|
| `--help` | print this table (also -h) |
| `--version` | print the version |
| `--model <provider/id>` | the model, over the configured one |
| `--system <text>` | extra system prompt |
| `--thinking <level>` | off, minimal, low, medium, high, xhigh, max |
| `--json` | print JSON lines (the event stream, for ask) |
| `--no-deltas` | with ask --json: drop the per-token message_update lines |
| `--no-tools` | with ask: offer the model no tools |
| `--yolo` | run without permission prompts |
| `--noclip` | no prompts, no sandbox; stops mistakes like deleting home, not a security boundary |
| `--auto` | let the policy judge each call (the default) |
| `--confirm` | ask before every write or command |
| `--allow-write <dir>` | let the sandbox write dir too; repeatable |
| `--scope <glob>` | with ask or acp: confine writes in the tree to this glob; repeatable |
| `--deny-write <path>` | with ask or acp: wall off writes under path; repeatable |
| `--deny-read <path>` | with ask or acp: wall off reads and writes under path; a file git holds is refused at launch; repeatable |
| `--deny-url <prefix>` | with ask or acp: wall off fetches of this URL prefix; repeatable |
| `--allow <rule>` | with ask or acp: pre-approve the calls this permissions.allow rule names; repeatable |
| `--name <title>` | with ask or acp: store a new session under this title |
| `--force` | with kill or stop: stop the daemon's workers at once, without the settle |
| `--turn <session>` | with kill or stop: cancel that session's turn alone, keeping it loaded |
| `--tokens <n>` | with ask or acp: run no tool call or model request past n fresh tokens |
| `--session-dir <dir>` | session storage root |
| `--cwd <dir>` | working directory |
| `--here` | work in this directory and claim no lane |
| `--isolation <kind>` | with ask or acp: worktree claims a lane even with lanes off; none is --here; container:<image> is a lane whose commands run in that image |
| `--binary <path>` | with worker replace: the built yi to serve from now on |
| `--if-running` | with worker replace: no daemon is a success |
| `--accept-kernel-loss` | with worker replace: a kernel variable that cannot be saved no longer holds the upgrade back |
| `--fix` | let doctor or gc change what it reports |
| `--socket <path>` | daemon socket path |
| `--on <host>` | console: join the daemon on this ssh host, or local; needs --cwd there |
| `--relay` | with serve: wait at the relay so paired laptops reach this daemon |
| `--for <target>` | with host file: the new machine's target triple |
| `--tls-host <host[:port]>` | with doctor: probe the negotiated key-exchange group |
| `--headless` | drive the tui or console without a terminal; acp: sessions nobody attends |
| `--lanes` | claim a lane in a headless or cassette run |
| `--solo` | bare yi opens the tui, not the console |
| `--keys <file>` | headless key script |
| `--control <socket>` | drive an interactive run from a socket |
| `--frames <dir>` | headless frame dump directory |
| `--faux <file>` | replay a reply cassette, no model call |
| `--record <file>` | record the headless drive as an asciicast |
| `--snap <file>` | one still frame of the headless drive |
| `--size <COLSxROWS>` | headless screen size, 80x24 by default |
| `--eval` | an eval harness run, which reads YI_LEVERS |
| `--deadline <secs>` | wall-clock limit for the run |
| `--continue` | resume the newest session for this directory |
| `--session <id>` | resume this session |
| `--schema <schema>` | answer JSON valid against this schema |
| `--check <command>` | after ask: probe, then re-prompt until this command exits 0 |
| `--match <text>` | with debug skills: explain local skill selection |
| `--replay <file>` | with debug skills: replay distinct messages without loading bodies |
| `--since <span>` | after stats: fold the sessions of this window |
| `--by <axis>` | after stats: group by model, upstream, day, prices, plan, skills or failures |
| `--top <n>` | after stats: list the n costliest sessions |
| `--show` | with bind: print the workspace id and home of this checkout |
| `--role <role>` | after models recommend: only this role |
