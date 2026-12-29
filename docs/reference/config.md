# Configuration

Rendered from `crates/types/src/settings.json`, `crates/tui/src/keymap.rs` by `python3 scripts/guardrails/check_docs_reference.py --write`. Edit the source, then run it.

`~/.yi/config.json` is the one config file. Every key is optional, and an unknown key is an error that names it. The console's settings pane (`⌥,`) and Yi Desktop's settings edit the same file; `yi debug config` prints what Yi read, secrets redacted.


## Models

| key | what it does | takes effect |
|---|---|---|
| `model` | provider/id a new session starts on; unset, models.primary decides. | next session |
| `thinking` | reasoning effort a new session starts with; unset is medium. One of `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, `ultra`, `persistent`. | next session |
| `promptCacheTtl` | prompt_cache_options TTL for Codex requests (30m or 12h); unset, provider default. | next session |
| `reasoningSummary` | reasoning summary for Codex models; unset, model default or auto. | next session |
| `verbosity` | text verbosity for models that support it; unset, model default. | next session |
| `outputEncryptedContent` | include output.encrypted_content in Codex requests; unset is off. | next session |
| `models.primary` | the main role; wins over model when both are set. | next session |
| `models.recent` | provider/id values /model lists first and ranks higher, newest first; the TUI writes it as you pick, edit it to pin one. | next session |
| `models.summarizer` | compaction and session titles; unset, the primary. | next session |
| `models.advisor` | the model asked for a second opinion (`advise`); unset, the session's own model answers. | next session |
| `models.classifier` | naming one (english) runs the local permission classifier. | daemon restart |
| `models.selector` | naming one picks the lines that explain a cut bash output. | next session |
| `models.webSearch` | OpenRouter model for web search; unset is deepseek/deepseek-v4-flash. | next session |
| `webSearch.engine` | OpenRouter server-search engine; unset is exa. | next session |
| `models.rewriter` | naming one restates a composer draft before it is sent; unset, no control is drawn. | next session |
| `models.suggester` | naming one proposes a next prompt in the empty composer when a turn ends and you pause; unset, none is shown. | next session |
| `rewrite.skill` | a skill whose body guides the rewriter after its own rules; unset, its rules alone. | next session |
| `rewrite.length` | where the composer's improve control starts, and where a pick in it is saved: how much a rewrite may add and how long it runs. One of `short`, `medium`, `long`. | next session |
| `rewrite.thinking` | reasoning effort of the rewriter, clamped to its model; unset is low. One of `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. | next session |
| `advisor.thinking` | reasoning effort of the advisor, clamped to its model; unset, as hard as the session. One of `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`. | next session |
| `claude.orgUuid` | orgUUID sent when `yi login claude` builds the authorize URL; --org-uuid overrides it. | next session |
| `claude.loginHint` | login_hint sent when `yi login claude` builds the authorize URL; --email overrides it. | next session |
| `claude.loginMethod` | login_method sent when `yi login claude` builds the authorize URL; --sso sets it to sso. | next session |
| `catalog.enabled` | false never fetches a provider's model list. | next session |
| `catalog.refreshHours` | age past which a session refetches the list (24). | next session |
| `routing.order` | provider names tried first, comma separated (DeepInfra, Together); others still serve if these fail. | next session |
| `routing.only` | provider names allowed, comma separated; a request fails when none of them serves the model. | next session |
| `providers` | endpoints you declare, each speaking one API, addressed provider/id, read once per process; edit in config.json. | daemon restart |

## Permissions

| key | what it does | takes effect |
|---|---|---|
| `permissions.mode` | the mode a run starts in; unset is auto. One of `auto`, `ask`, `yolo`. | next session |
| `permissions.allowWrite` | directories the sandbox lets a run write besides the workspace, comma separated; --allow-write adds more. | next session |
| `permissions.allow` | calls that run unasked, one per entry as TOOL PATTERN (bash cargo test*); a run with nobody to ask prints the entry that would allow a refused one. | next session |
| `sandbox.egress` | hosts a contained command reaches unasked, beside the registries Yi seeds; any other host asks. | next session |
| `sandbox.hostRecipes` | a call and the paths pinned to the trunk on origin, under which it runs outside the sandbox. | next session |
| `classifier.url` | the sidecar's address; unset, the daemon starts one. | daemon restart |
| `classifier.timeoutMs` | one decision's deadline. | next session |
| `classifier.approve` | before approval existed: false waits for the user. | next session |
| `classifier.approval` | when it answers an auto-mode ask; unset is instant. One of `instant`, `after-delay`, `wait-for-user`. | next session |
| `classifier.allowAt` | confidence at which it allows a command. | next session |
| `classifier.allowDestructiveAt` | confidence at which it allows a destructive one. | next session |
| `classifier.askAt` | confidence below which it asks the person. | next session |
| `classifier.askTimeoutSecs` | after-delay's wait before it answers; 0 never hands over. | next session |
| `classifier.screenAt` | score at which outside text is marked as addressing the agent; unset is 0.8. | next session |
| `classifier.screenMaxChars` | how much of a longer outside text the screen reads; unset is 96000. | next session |

## Tools

| key | what it does | takes effect |
|---|---|---|
| `bash.autoBackgroundMs` | a command running longer moves to the background; unset, never. | next session |
| `edit.freeformGrammar` | send the patch language as a provider grammar. | next session |
| `mcp.enabled` | turn MCP servers on. | next session |
| `lsp.enabled` | give the model the lsp tool, with lsp.provider at lsp. | next session |
| `lsp.provider` | ripwire keeps legacy behavior; lsp enables the shared language-server engine. One of `ripwire`, `lsp`. | next session |
| `lsp.maxServers` | maximum concurrent language-server processes admitted by the daemon or local process. | next session |
| `lsp.multiServer` | query every applicable server and attribute each result by provider. | next session |
| `lsp.apps` | completion, problems, rename and definitions in the editor, from the language servers installed here. | next session |
| `lsp.servers` | your own server definitions; edit in config.json. | next session |
| `mcp.tokenStore` | where MCP OAuth tokens are kept. | next session |
| `kernel.prewarm` | boot the Python kernel at session open; unset is on. | next session |
| `skills.global` | home-root skills the catalog lists. | next session |
| `skills.routing` | pointers, preview or auto; unset is pointers. One of `pointers`, `preview`, `auto`. | next session |
| `plan.staleReminderTurns` | turns before an untouched plan is mentioned. | next session |
| `plans.dir` | relative to the workspace; unset is .yi/plans. | next session |
| `browser.engine` | the engine every page runs on: moli, fetched and verified on first use, or chrome, the optional plugin. One of `moli`, `chrome`. | console restart |
| `browser.automation` | what the model drives pages with: moli, or agent-browser, the optional plugin. One of `moli`, `agent-browser`. | next session |

## Agents

| key | what it does | takes effect |
|---|---|---|
| `rlm.maxDepth` | how deep subagents may nest; unset is 1. | next session |
| `mail.hopLimit` | letters a chain between sessions may run before a send is refused; unset is 20. | daemon restart |
| `node.slots` | cap on live kernels this machine holds at once; unset is unlimited. | daemon restart |
| `node.isolation` | placements a spawn may ask for. | daemon restart |
| `relay.url` | host:port of the yi relay a paired host and its laptop dial; unset is the built-in relay. | daemon restart |
| `relay.listen` | address:port, such as 0.0.0.0:7421, the server on this machine keeps its own yi relay at; unset runs none. | daemon restart |
| `lanes.enabled` | start each root session in its own worktree. | next session |
| `lanes.slots` | worktrees kept per repository. | next session |
| `lanes.land` | program and arguments that land a lane. | next session |
| `yi.source` | a checkout of Yi's own code on this machine; set, a session that is blocked by a fault in Yi is told where to fix it. | next session |
| `memory.importClaude` | each session start imports the Claude Code memories of this directory and of ~/.claude/memory; false leaves them out. | next session |
| `hosts` | machines by name: one a box may run on is {"build1": {"ssh": "me@build1"}} and needs boxlite on its PATH; one paired through the relay holds the noiseKey yi host pair adds; edit in config.json. | next session |

## Budget

| key | what it does | takes effect |
|---|---|---|
| `spend.alertTokens` | a notice per multiple a session and its children cross. | next session |
| `spend.alertUsd` | a notice per multiple of dollars a session crosses. | next session |
| `spend.dayAlertUsd` | a notice per multiple spent in the local day. | next session |
| `check.gate` | the one command that judges this project; a tree check with no command runs it. | next session |
| `check.gateBudgetS` | seconds the gate may run; unset is 600. | next session |
| `ask.waitSecs` | seconds before a question goes on with its recommended option; 0 always waits. | next session |
| `compaction.at` | compact past this many tokens; unset or 0, the window decides. | next session |
| `compaction.reserve` | the window kept clear for the summary request; unset, the model's own output ceiling plus 13,000, never below 16,384. | next session |

## Interface

| key | what it does | takes effect |
|---|---|---|
| `console.autoSide` | open the Review pane beside a session that edits files. | at once |
| `console.titleIntro` | play the title animation when the console starts. | console restart |
| `console.titleWeights` | scene name to weight, e.g. kali 8, echo 2; a weight of 0 turns a scene off, all zero turns the title off. | console restart |
| `console.sidebar` | the state the sidebar starts in: rail, full, or hidden; ⌥b cycles it and writes the state it lands on. One of `rail`, `full`, `hidden`. | console restart |
| `console.projectOrder` | project directories in the order the sidebar lists them; dragging a project header or ⌥⇧↑↓ writes it. | console restart |
| `browser.path` | a Chrome, Chromium or Moli to run instead of the engine's own; unset, the engine's is found. | console restart |
| `recap.auto` | say where finished work stands after five quiet minutes, and on return to a session that finished unseen; /recap works either way. | next session |
| `health.notice` | say so when a session hit the same Yi failure over and over; yi stats --by failures works either way. | next session |
| `telemetry.enabled` | write one span per request, tool call and turn beside the session. | next session |
| `tui.pace` | the streaming speed in both UIs; 0 paints at once. | console restart |
| `tui.follow` | slide one row, jump half a page, or hold still as text arrives; unset uses Reduce Motion, then page. One of `slide`, `page`, `still`. | at once |
| `tui.subagentLingerS` | finished subagent rows leave the table after this many seconds; 0 closes them at once. | console restart |
| `tui.typos` | underline a misspelled prose word in the composer with the Mac's own spelling checker; no marks elsewhere. | console restart |
| `tui.complete` | the gray ending after the cursor: ngram uses the words of your recent prompts, apple the Mac's dictionary, auto both. One of `off`, `auto`, `ngram`, `apple`. | console restart |
| `tui.autocorrect` | on space, replace the word just typed with the Mac's correction for it. | console restart |
| `theme.dark` | a shipped theme or ~/.yi/themes/<name>.json for a dark terminal; on one, moving through the list previews it and Enter saves; elsewhere Enter only saves; pane chrome keeps its session colour. | at once |
| `theme.light` | a shipped theme or ~/.yi/themes/<name>.json for a light terminal; on one, moving through the list previews it and Enter saves; elsewhere Enter only saves; pane chrome keeps its session colour. | at once |
| `theme.callColor` | colour the code a tool call ran, a shell command or a notebook cell; off draws it in one tone. | console restart |
| `theme.resultColor` | colour a tool call's result: code by language, search hits, failing words and paths; off, the default, draws it in one grey tone with no colour at all. | console restart |
| `theme.toolColor` | the older single switch: on colours the call and the result; off leaves the call its own colour and the result grey, the defaults above. | console restart |
| `keys` | the solo TUI's key bindings; edit in config.json. | next solo chat |
| `open` | a name and a command per app, `{path}` standing for the message saved as markdown. | console restart |
| `console.autoWatch` | open a quiet pane beside the chat for each command the agent moves to the background; off, the agent can still show one. | at once |
| `console.sound` | play a short chime when a turn you sent from here ends: here is this console or one app, and on a phone it is the system's sound with a notice; while the console's window is in the background the terminal's own notice says it finished too. | console restart |

## Local

| key | what it does | takes effect |
|---|---|---|
| `local.autoStart` | start a local engine when a session picks one of its models and nothing answers; unset is on. | at once |
| `local.splash` | model, port and extra flags `yi local start splash` serves; set from /local or yi local. | at once |
| `local.splash.model` | owner/repo[:variant] or a local path. | daemon restart |
| `local.splash.port` | the loopback port splash listens on, unset a free one. | daemon restart |
| `local.splash.args` | flags passed to splash after Yi's own. | daemon restart |
| `local.llamaCpp` | model, port and extra flags `yi local start llama-cpp` serves; set from /local or yi local. | at once |
| `local.llamaCpp.model` | owner/repo[:variant] or a local path. | daemon restart |
| `local.llamaCpp.port` | the loopback port llama.cpp listens on, unset a free one. | daemon restart |
| `local.llamaCpp.args` | flags passed to llama.cpp after Yi's own. | daemon restart |
| `local.mlx` | model, port and extra flags `yi local start mlx` serves; set from /local or yi local. | at once |
| `local.mlx.model` | owner/repo[:variant] or a local path. | daemon restart |
| `local.mlx.port` | the loopback port MLX listens on, unset a free one. | daemon restart |
| `local.mlx.args` | flags passed to MLX after Yi's own. | daemon restart |

## Keys

`keys` binds a keystroke in the chat composer to an action, such as `"keys": {"ctrl-j": "insert-newline"}`. A keystroke is `ctrl-`, `alt-` and `shift-` before a key. Up and down are bound to `history-prev` and `history-next` unless a config moves them: at the edge row of the box they recall the last prompt, and up takes back a message still waiting to be sent so it can be edited. The actions:

`submit`, `insert-newline`, `abort`, `quit`, `history-prev`, `history-next`, `toggle-expand`, `toggle-hud`, `external-editor`, `focus-child`, `focus-parent`, `focus-next-sibling`, `focus-prev-sibling`, `raise-effort`, `lower-effort`, `cycle-model`, `cycle-model-back`, `open-model-picker`, `history-search`, `paste-image`, `cycle-rewrite`.
