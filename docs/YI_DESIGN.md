# Yi design

Yi is a coding agent written in Rust: one `yi` binary, a persistent Python kernel beside it, and
sessions stored in Pi's v4 session JSONL format. This document states what the code does. §3
names the primitives; each primitive section lists its invariants, owner, state, shapes and the
D-rows in [ARCHITECTURE.md](ARCHITECTURE.md) that settle it.

## 1. Scope
### 1.1 What Yi is
| Topic | Decision | Settled by |
|---|---|---|
| Language | Rust workspace of 18 crates (§2); every dependency declared once in `[workspace.dependencies]` (§18) | D31 |
| Session file | Pi's v4 session JSONL format: a header, then one `Mutation` per line; any other version is rejected (§4.1) | D32 |
| Pi RPC | `yi rpc` serves Pi's RPC JSONL command names plus Yi's own (§17.1) | |
| Providers | Five wire APIs (Anthropic messages, OpenAI completions, OpenAI responses, Cursor agent, Antigravity Code Assist) plus `faux`; a compiled-in model catalog, plus providers `config.json` declares on any of the first three (§5) | |
| Login | `yi login` / `yi logout` in `yi-oauth`; no provider identity is compiled in except `cursor`, `openai-codex`, `claude` and `antigravity` | D191 |
| MCP | A one-shot CLI (`yi mcp`), compiled into every build, refused unless `mcp.enabled` is true; the agent reaches it through `bash` and the kernel, never a registered tool (§7.6) | D36, D71 |
| Python | A Jupyter kernel over ZeroMQ, its package embedded in the binary, its toolchain a pinned, verified uv (§9) | D156, D238 |
| Permission | Modes and rules, a per-segment command classifier, a catastrophic denylist, Seatbelt containment on macOS (§8) | D81, D205 |
| Worktrees and node | Resource admission: a root session claims a git worktree slot unless `--here`, `lanes.enabled: false` or no repository (§14); one machine is a node card, `~/.yi/node.json`, and with `node.slots` set every live kernel on it takes one of that many slots or shares its family's, unset none waits (§9); a root or a child may run its commands in a local container (§11, §14) | D119, D203, D285, D286 |
| ACP | v2 only; a lower `protocolVersion` gets a version-mismatch error; the wire is hand-rolled and held to a vendored upstream schema tag (§17.2) | D1, D40, D328 |
| Workspace | `yi serve` owns sessions; `yi console` is an ACP client over its socket; bare `yi` on a terminal opens the console, `--solo` the TUI (§17) | D95, D118 |

### 1.2 Not in scope
A top-level feature enters only when one leaves, and this list changes in the same commit.
`isolation=` as the kernel's noun for a child's files left when `Tree` entered: it stays an alias plan
documents carry, cut at `HEAD` and merged by commit (§14) ·
A resident MCP client or MCP as a registered tool · ACP v1 · unattended skill creation or
self-modification (a `just refine` variant lands only as a PR the owner merges) · embeddings and
semantic search · a resident debug adapter (one runs only while a person debugs, §17) · a JavaScript runtime or Node sidecar that is not a language server · embedding
`yi-runtime` through N-API or WASM · document converters compiled into the binary · Windows · dynamically loaded plugins (extensions are
in-process Rust, §6; a `yi plugin` is a pinned external program whose reader is compiled in,
§17.1) · a GUI that is not `desktop/`, the Mac client of `yi serve` (§17.5) · a model tool for the console's browser pane, which shows the user a page and gives
the model nothing (`show`, §7.1, points at a file and is answered; driving the desktop is the `agent-desktop` plugin's, and a web page the
`agent-browser` plugin's, §17.1) · email, or any capability that is not a coding agent other
than those plugins ·
server-side terminal-frame streaming or blit
encoding in the console (a terminal pane's PTY is the console's own, §17.4) · the console's
Tape pane, a session's ledger over wall time (left when the terminal pane entered) · a keys overlay beside the settings page (the keys are its tab) · a scheduled job that puts its own text in front of the model or runs saved code
(a tick creates a todo, §15.2) · a polling probe ladder (an `External` probe is an `exec`
channel wait, D287) · channel consumer groups and a channel home on another machine · placement in a cloud, and a kernel or
agent loop inside a container or a VM (a contained or boxed session's kernel stays on the host,
D286; a microVM or a box on another machine is placed by the place broker, §9.2, and is not an agent
loop; attaching to a daemon on another machine and placing a child there over SSH are in scope,
#2764) · Claude Code tool hooks (left when another machine entered scope, #2764) · a local model
server Yi starts or installs (the Laya classifier sidecar left when
the classifier moved to Jev through OpenRouter) · a model that reviews an auto-mode ask before the
user (`models.autoReview`, left for `desktop/`, #2257: the classifier settles what it can and the user
answers the rest).

## 2. Crates and dependency direction
A folder `crates/x/` is the crate `yi-x` (`scripts/guardrails/check_manifests.py`). The internal
dependency graph is the allowlist in `scripts/guardrails/boundaries.toml`; `check_boundaries.py`
fails on an undeclared edge, an unlisted crate or a stale entry. Size ceilings are in §18.6.

| Crate | Owns | Internal deps |
|---|---|---|
| `yi-types` | Serialized shapes: messages, events, entries, wire, config, plan, mail, lane, url | none |
| `yi-compress` | Gzip container shared by the token and tarball paths | yi-types |
| `yi-loop` | `run_loop`, `LoopConfig`, `AgentTool`, interrupt signal, tool-name repair | yi-types |
| `yi-ai` | Provider streams, model catalog, retry, SSE | yi-types, yi-oauth |
| `yi-oauth` | PKCE, loopback callback, token store, `login`/`logout` | yi-types |
| `yi-orb` | Orb geometry and kitty-graphics painter | yi-types |
| `yi-session` | Session store: JSONL and in-memory repos, ids, queries | yi-types |
| `yi-context` | Token accounting, compaction cut point, context assembly | yi-types, yi-tools |
| `yi-permission` | Modes, rules, command classifier, catastrophic denylist | yi-types |
| `yi-tools` | `Tool` trait, builtin tools, hashline edits, bash jobs, sandbox, checkpoints | yi-types, yi-permission |
| `yi-mcp-cli` | The `yi mcp` one-shot JSON-RPC client | yi-oauth, yi-types |
| `yi-kernel` | Jupyter client: connection file, ZMQ framing, HMAC, snapshot, uv install | yi-types |
| `yi-lsp` | Language-server registry, stdio protocol, process lifecycle, documents and capabilities | yi-types |
| `yi-runtime` | `AgentSession` and everything that composes the crates above | yi-types, yi-loop, yi-ai, yi-session, yi-context, yi-permission, yi-tools, yi-kernel, yi-lsp, yi-browser |
| `yi-acp` | ACP v2 server and the `yi serve` daemon | yi-types, yi-runtime, yi-lsp |
| `yi-tui` | The ratatui shell | yi-types, yi-runtime, yi-orb |
| `yi-console` | The multi-pane workspace, an ACP client of the daemon; links `yi-runtime` through `yi-tui` | yi-types, yi-tui, yi-browser |
| `yi-browser` | Chrome discovery, the `yi __fds` shim, the CDP pipe and its router | yi-types |
| `yi-cli` | The `yi` binary, composition root, `yi rpc`, `yi ask` | yi-types, yi-runtime, yi-lsp, yi-acp, yi-tui, yi-console, yi-mcp-cli, yi-browser |

`yi-tui` and `yi-console` are optional in `yi-cli`, behind its default feature `tui`. Rules:
- `yi-types` depends on `serde`, `serde_json`, `sha2` and `thiserror` only: no async, filesystem
  or network code. It holds per-module error shapes, never a workspace error enum.
- `yi-loop` depends on `yi-types` alone among Yi crates. `run_loop` is infallible: it returns
  the new messages, and failures arrive as events and `ToolOutcome { is_error }`. The one
  `Result` in its public API is `AgentTool::validate`.
- `yi-runtime` is the only non-test constructor of `LoopConfig`.
- Surfaces (`yi-acp`, `yi-tui`, `yi-console`, `yi-cli`) never depend on `yi-tools`, `yi-ai` or
  `yi-permission`. `yi-console` declares no `yi-runtime` dependency, yet its build contains
  `yi-runtime`, because `yi-tui` depends on it. The seam that would cut that path runs through
  `yi-tui`, between the pane engine the console reuses and the in-process shell that hosts an
  `AgentSession` (`SessionPort` for `AgentSession` in `port.rs`, `app/bridge.rs`); engine files
  call `yi_runtime` helpers too, so the cut moves those. It is not made.
- Only `yi-cli` depends on `yi-mcp-cli`.
- `yi-browser` starts the user's Chrome, through `yi __fds`, and runs `yi plugin add chrome`
  when there is none, for the console's browser pane; `yi-runtime` depends on it only to retain
  crashed browser profiles.
- Advise, schedule, goal, subagent, mailbox, lane, plan, fetch, memory and prompt extensions are
  modules of `yi-runtime` (`crates/runtime/src/lib.rs`), not crates.
- `python/yi_runtime` (distribution `yi-runtime`) has two import packages: `rlm`, the host
  bridge, and `yi`, the plan library (§9). `python/skills` holds the kernel skills.

## 3. Primitives and composition
| Primitive | What it is | § |
|---|---|---|
| Session | An entry tree on disk plus a loop turn fed by one ordered run queue | §4 |
| Provider | A model stream behind `StreamFn`, chosen by role from the catalog | §5 |
| Prompt fragment | A ranked system-prompt slot, or fenced yard text, attached by an extension | §6 |
| Tool | A registered, byte-priced table entry the model calls | §7 |
| Permission | A decision per tool call: allow, contain (sandboxed), ask or deny | §8 |
| Kernel | A persistent Python process that reaches the host only through named host requests | §9 |
| Url | The one reference type, `scheme://path#fragment`, resolved by `fetch` | §10 |
| Child | A family member admitted under a lease, ending in one typed exit | §11 |
| Lease | The tokens and deadline a child draws from its parent's own, never more | §11 |
| Wall | A hereditary deny set over paths and URLs that only narrows down the family | §11 |
| Envelope | A message written to the receiver's session store before delivery | §12 |
| Todo | One unit of work, the same type in a session list and in a plan | §13, D282 |
| Plan and contract | A hash-chained op journal over todos; a done-predicate over a frozen attempt | §13 |
| Lane | A leased git-worktree slot with a moving hand-back | §14 |
| Node | One machine's card of kernel slots, which every live kernel is admitted against | §9, D285 |
| Schedule | A clock subscription whose tick creates a todo | §15.2, D283 |
| Channel | A durable JSONL buffer that adapters append to and a blocked todo waits on | §15.2, D287 |

| Capability | Composed from | Settled by |
|---|---|---|
| Worktree-first root session | Session + Lane | D119, D203 |
| `/land` a session to a merged PR | Lane + landing state events | D144 |
| Delegate a todo to a worktree child | Plan + Contract + Child + Lane (candidate, then integration) + Envelope | D195, D224, D225 |
| `fork_join` / `scatter` | Kernel (`yi` library) + Plan + Child | D212 |
| Review pod | Kernel shapes + Child (reader) per brief + arbiter + Contract | D217 |
| Service with a stable name | Child (service standing) + restart policy + Envelope | D218 |
| Child asks the human | Envelope (request to parent) + child flag | D233 |
| Shared family objects | Kernel `rlm.put` / `rlm.get` + Url (`family://`) | D164 |
| Paged reading of anything | Url + `fetch` pages | D213 |
| Heartbeat | Schedule + Todo + Session run queue (steer or follow-up) | D283 |
| Next-step hints | Tool result + procedural graph | D219 |

## 4. Session
An append-only log on disk (§4.1) plus one in-memory run (§4.2-§4.5).

### 4.1 Session file
The file is Pi's v4 session JSONL format, a byte-level contract: a header, then one mutation/line.
- Line 1 is `JsonlV4Header`; a version other than 4 is rejected. Each later line is a `Mutation`
  tagged `kind`: `entry` (optional `lane`, flattened `Entry`), `record` (`LaneRecord`), `lane`
  (`seq, lane, leafId`) or `fact` (`seq` + `name|label|goal|plan`).
- The store stamps `parentId`, `seq`, `timestamp`, appends the line, then applies it; no fsync.
- Lanes are named leaf pointers, `main` first; fork, rewind and navigate create or move a lane,
  never copy or delete. `LaneRecord`s are preserved; Yi keeps no operation log. Goal and plan are
  facts outside the entry tree, so compaction cannot drop them.
- A load never writes. A last line failing as JSON syntax or EOF is a torn write: the load skips
  it, and the store's first write atomically rewrites the file to its valid prefix (a whole last
  line missing its newline is read and gets one). Any other bad line fails the load.
- `pi_v4_fixtures_roundtrip_byte_identical` re-serializes every line and whole file of
  `crates/types/tests/fixtures/v4-*.jsonl` byte-identically; `JsonlRepo` and `MemRepo` pass one
  suite, `crates/session/tests/conformance.rs`. Ids are validated before any path join.
- Owner: [`crates/session/src/`](../crates/session/src/); Settled by: D32, D33, D78, D115
- State: `SessionRepo { create, open, list, delete, fork }` → `Arc<Mutex<SessionStore>>`;
  `Entry { Message, ModelChange, ThinkingLevelChange, ActiveToolsChange, Compaction,
  BranchSummary, Custom }`; `Fact { Name, Label, Goal, Plan }`. Yi's `custom` entries:
  `checkpoint` (§7.7), `todo`, `todo_intercept`, `plan_op` (§13), `fetch` (§10), `agent_message`,
  `agent_message_read`, `human_answer` (§12), `lease` (§11), `ext_state2` (v1 `ext_state`),
  `ext_record`.
- Shapes: [`wire.rs`](../crates/types/src/wire.rs), [`entry.rs`](../crates/types/src/entry.rs),
  [`record.rs`](../crates/types/src/record.rs); `~/.yi/sessions/--<cwd, / \ : as ->--/
  <createdAt>_<id>.jsonl`; a child's is a flat file in its own directory.

### 4.2 Loop
`yi_loop::run_loop` runs turns until the model calls no tool and nothing is queued; yi-types only.
- `async fn run_loop(&mut LoopContext, Vec<AgentMessage>, &LoopConfig, &InterruptSignal, emit,
  &impl StreamFn) -> Vec<AgentMessage>`. Failures are values: `StopReason::Error` or `Aborted`
  ends the run; `AgentTool::validate` is the one `Result`. Every exit emits `AgentEnd`.
- Per request: `maybe_compact` → `transform_context` → `convert_to_llm` → `StreamFn::stream`;
  once the interrupt has fired neither `maybe_compact` nor `StreamFn::stream` runs (§4.5).
  Steering is taken after each turn; follow-ups only when the loop would end.
- A maximal run of `Parallel` calls executes concurrently; the first `Sequential` call closes it.
  The first failed write or command (`AgentTool::gates_message`, judged by `shown_failed`, so a
  non-zero exit counts) ends the message's work: every later call is answered `not_run`, naming
  it, except a read or a search (`AgentTool::runs_after_failure`), unless an interrupt answers it
  `aborted` first. A failed read or ledger call ends nothing. A message of more than
  `MESSAGE_CALLS` (64) calls runs none of them.
  `StopReason::Length` fails every tool call in the message unrun.
- An unknown tool name is repaired only by a unique normalized match (case, separators,
  namespace prefix, `tool` affix). Text opening `<tool_call>` with no call is `UNPARSED_MARKUP`.

| guard ([`run.rs`](../crates/loop/src/run.rs)), a hidden `custom` message | rule |
|---|---|
| `repeat_break` | window of 6 signatures (tool batch by name+args, or text cut at 256 chars); sent once when a batch has 3 copies and the last 3 turns repeated; 6 copies end the run; bash job polls never count; a follow-up clears the window |
| `length_redrive` | after a tool-less `Length` stop; 3 consecutive length stops end the run |
| reasoning cut | 48,000 reasoning chars set the cut flag (§4.5); kept as a bare `Length` stop and re-driven; 6 cuts per prompt end the run |
| `stream_retry` | once per error streak, when the error turn showed no text and no call |

- Owner: [`crates/loop/src/`](../crates/loop/src/); Settled by: D145, D163, D175, D178, D179, D197, D245
- State: [`LoopConfig`](../crates/loop/src/config.rs) (the hooks above);
  `ExecutionMode { Sequential, Parallel }` (default `Parallel`); `NextTurn { model, thinking }`.
- Shapes: `AgentEvent { AgentStart, AgentEnd, TurnStart, TurnEnd, MessageStart, MessageUpdate,
  MessageEnd, ToolExecutionStart, ToolExecutionUpdate, ToolExecutionEnd, PermissionRequested,
  PermissionResolved, ChildUpdate, LandingState }` ([`event.rs`](../crates/types/src/event.rs));
  `MessageUpdate` carries one delta, folded by `event::apply`; usage rides `MessageEnd`.

### 4.3 Run queue
- `prompt` returns at admission, `SessionError::Busy` while running. `steer` holds mail, host
  notices and steers; `follow_up` holds follow-ups; both in memory.
- `deliver(message, wakes)` answers under the status lock: `Queued`, `Woken` or `Inboxed`.
- An envelope queues once; a sender's newer progress replaces its queued one; an entry whose
  `news` test is false is dropped unread. On resume, unread `agent_message` entries re-enter.
- Every run end goes through `settle`: under the status lock it starts the next turn on the oldest
  waking entry, else a follow-up unless aborted, else goes `Idle`.
- Owner: [`crates/runtime/src/session/run.rs`](../crates/runtime/src/session/run.rs);
  Settled by: D230
- State: `Status { Idle, Running }`; `Queued { message, wakes, news }`;
  `Delivery { Queued, Woken, Inboxed, Answered }` ([`mail.rs`](../crates/types/src/mail.rs))

### 4.4 Context and compaction
- Path: `main`-lane entries → `yi_context::project` (at attach; non-message entries dropped,
  starts at the latest `Compaction`'s summary + `retained_tail`) → session messages →
  `transform_context` (environment block) → `yi_context::convert_to_llm` → provider.
- `convert_to_llm` reads bare only its requester's words: a user message attributed `user` or
  `task`, or one dated before attribution existed. Every other user-role message (`host(source)`,
  undated `unproven`), every `custom` kind and both summaries arrive as
  `<yi_internal_context source="…">`; compaction drops the kinds `heartbeat_prompt, advisory,
  goal_prompt, ledger_prompt, plan_dispatch, reminder, fragment, todo_intercept` (D352).
- Reclaim runs inside the run's `convert_to_llm`, before compaction is ever due: a tool result
  at least 1,200 chars long and 5 requests old (never `ask_user`, `plan`, `todo`, or the newest
  `read` of a file the session edited, by the `[path#TAG]` headers the tools print) is cut once the
  tokens dropped × requests so far beat ten reads of the tokens after the first cut, or the cache
  lapsed; at least 2,000 tokens, on every route whatever its price.
  A `read` or `grep` result whose `[path#TAG]` headers all still match the files on disk is kept past
  the age floor while the last reply's context use is under `reclaim.keep_below_pct` (30) of the window.
  A `custom{reclaim}` entry names the cut results, which render from then on as one
  `[reclaimed: … get it: read("history://self/<entry>")]` line; the stored results never change.
- `annotate` writes `custom{annotation}`: `pin` keeps the newest result whose call contains
  `call` out of every cut and carries it whole over a compaction, `discard` waives its age and size floors, and a `finding` (note ≤ 280
  chars) is listed whole under `[Findings]` in every compaction view.
- Due when scheduled (`/compact`, `compact.run`), or at one of two limits on the whole request (last
  usage + bytes/3 after it). Unfinished work compacts past 80% of the window, or where the reserve
  for the summary request starts when that is sooner. A finished answer is followed by a compaction
  past 45% of the window, never under `keep_recent` plus twice the reserve, which a compaction can
  get under. Both limits come down to `compaction.at` when that is lower (a root session's ceiling,
  raised with a warning to the same floor). The reserve
  is `compaction.reserve`, 16,384 unset, and never below the model's own output ceiling capped at
  20,000 plus the 13,000 the summary request needs. Three failed summaries in
  a row, or three compactions refilled within three runs, pause auto-compaction with one notice
  until `/compact`. The status a surface reads carries that level: ok, warn, compact, blocked. A
  usage the latest compaction kept in its tail is stale, and with none the messages count alone
  at bytes/3.
  The cut keeps 20,000 recent tokens, never at a tool result; up to 64,000 tokens of summarized
  user text join the tail.
- The compaction after an answer runs only in a root session that stays open, and only when nothing
  is still going: no running command, child, test run or debugger, no open `wait` or watch, no
  message waiting, no failure or interrupt. A message sent while it runs waits and then starts. It
  respects the pause above and never counts toward the refill part of it.
- A compaction carries exact text beside the summary: pinned results first, then the files the
  session edited since the last one, newest edit first, read again from disk through the session's
  own `read` at the lines it had shown, each under its `[path#TAG]` header so the next edit needs no
  read. One `compaction_kept` message holds it, at most 10,000 tokens (`KEPT_CAP`) and never more
  than `keep_recent`; what does not fit is cut with a row naming the read. It is dropped when the
  next compaction builds its own, or when the replacement would not fit the window with it.
- The summarizer replays the loop's request (system prompt, tools, effort of its last request) and
  converted messages plus a trailing directive; `models.summarizer` on another model sends no tools
  or thinking. A blank or failed reply retries once without the first quarter, cold; a cold
  attempt has no tools, so it sends the history as one labeled text (`serialize_conversation`,
  tool output indented under its label); with another summarizer model every attempt is cold.
  If that fails too the history stays, one `[compaction failed: …]` notice is queued, and the
  run asks no more (the next prompt retries, `/compact` instructions kept). A history at or past
  the window gets two cold attempts instead, never opening on a tool result; if both fail, the
  oldest messages leave the view until the rest fits at bytes/3 beside the system prompt, tools
  and summary. The first user message after the summary, the work's opening message (the run's
  prompt or a mid-run follow-up) and the earlier summary's words stay; the cut is never a tool
  result. The summary keeps the view, and one `[compaction elided N earlier messages …]`
  text ends it, marks the gap and tells the user (D337). The summary leads with `<yi_compact_view>`.
- A compaction whose entry fails to write is not applied: history and window stay as they were, a
  `[compaction not saved: …]` notice reaches the model, and auto-compaction pauses until an
  explicit `/compact` succeeds.
- Owner: [`crates/runtime/src/compaction.rs`](../crates/runtime/src/compaction.rs),
  [`crates/context/src/`](../crates/context/src/)
- Shapes: `Entry::Compaction { summary, retained_tail, tokens_before, details?, usage? }`,
  [`CompactionDetails`](../crates/types/src/compaction.rs) `{ readFiles, modifiedFiles, window?,
  extra }`. Settled by: D115, D337, D338

### 4.5 Interrupt
- `abort` fires `InterruptSignal` (bumps `epoch`, sets `fired` and the request's `cut`, wakes
  waiters), so the provider stops on the wire at its next SSE event; a run clears `fired` only
  if the epoch is the one read at admission. A streaming request ends with its partial as
  `Aborted`, one waiting out a reasoning cut's drain included; every call not yet run is
  answered `ToolErrorKind::Aborted` with its start and end events; running tools see their
  cancel flag. A fired interrupt sends no further request, a compaction summarizer's included:
  the run settles as an empty `Aborted` turn.
- `cut` is one request's flag, set by the loop at a reasoning budget or deadline and by a fire,
  and read by provider pumps between SSE events; each request opens with a fresh one, so a
  later request never clears an earlier request's cut.
- Owner: [`crates/loop/src/interrupt.rs`](../crates/loop/src/interrupt.rs); Settled by: D163, D245

## 5. Provider
yi-ai streams one assistant message per request as `AssistantMessageEvent`s on a 256-slot channel.
- Dispatch by `model.api`: `anthropic-messages` (`anthropic`), `openai-responses` (`openai`,
  `openai-codex`), `openai-completions` (`openrouter`, `google`, `fireworks`), `cursor-agent` (`cursor`);
  `kimi` models take any of the first three by their listed `protocol`, Moonshot's wire rules
  derived from the route. Any other api is faux. Catalog:
  deflated bundle overlaid by `~/.yi/catalog/<provider>.json`, then the `providers` the config
  declares. Model: `--model`, else `models.primary`, else `model`; none is built in.
- Web search is a separate non-streaming completion: `models.webSearch`, else the primary model
  when its provider searches, calls that provider's own server search (OpenRouter's server tool
  with Exa as the engine, Anthropic's `web_search`, OpenAI's Responses tool, Google's grounding).
  It never selects a primary model.
- Custom providers: `providers.<id>{baseUrl,api,apiKeyEnv,apiKey,models[{id,name,reasoning,input,
  contextWindow,maxTokens,cost,readTimeoutSecs}]}` in `~/.yi/config.json`, addressed `<id>/<model>`, each speaking
  `api`: `openai-completions` (unset), `openai-responses` or `anthropic-messages`, any other value
  refused at load; an id a built-in provider, `laya` or `faux` holds refuses at load, except
  `lyber`, whose existing custom entries take precedence over the built-in provider. Explicit
  models merge after the cache, so no refresh rewrites or drops them. An empty or omitted list
  instead discovers `baseUrl/models` on first selection or model listing, caches the result for
  the process, and never delays startup for an unrelated provider.
  Built-in Lyber is the same discovery with no entry: `https://api.lyber.ai/v1/models`, asked only
  when a Lyber key exists.
  Requests go through that api's adapter at `baseUrl`, which each appends its own path to:
  `/chat/completions` and `/responses` (so a base ends in `/v1`), `/v1/messages` (so it does not);
  completions with plain `max_tokens` (`compat.plainMaxTokens`) and none of OpenAI's own fields,
  Messages with the key as a bearer token (`compat.bearerAuth`) instead of `x-api-key`, as the
  OpenAI wires send it. Key:
  `apiKeyEnv`'s variable, else `apiKey` (a literal placeholder that is not a secret), else a token
  in the yi-oauth store under
  `~/.yi/providers/tokens`; none is a missing-credential refusal naming the variable. A
  real key belongs in the variable, never in `config.json`. The block is read once per process: an
  edit takes hold on restart. `yi doctor` has a `providers` row naming each, its api and where
  its key resolved.
- Credentials: env key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `OPENROUTER_API_KEY`,
  `GEMINI_API_KEY`, `FIREWORKS_API_KEY`), else the yi-oauth store; OAuth refreshes before use,
  falling back to disk.
- Retry before the response body only: 408, 409, 429, 5xx, transport errors, and an OpenRouter
  402 whose `metadata.reason` is `in_flight_budget_exhausted` and that names a wait; 3
  attempts, 300 s wall; `retry-after(-ms)` if ≤ 60 s, else 0.5 s·2ⁿ ≤ 8 s, no jitter. A
  server wait past 60 s or `x-should-retry: false` ends the turn stamped `retry refused:`, which
  the loop reads as final; `x-should-retry: true` retries any status.
- A read timeout is the model's `readTimeoutSecs` (default 900 s) and bounds one read, so an idle
  gap between chunks and not the whole body; a timeout is neither retried nor resent, and its
  refusal names the field, the default and the attempts that ran. A pooled socket takes the same
  limit again when it is reused (the vendored ureq clears it on return), ends the same way, drops
  the pooled agent, and is never sent twice. A child's model keeps `readTimeoutSecs` or 900 s.
- A wait on a provider's socket runs in slices of 1 s under that limit, each asking whether the
  turn was cut or its reader is gone; either closes the connection, so a silent provider is not
  billed on. Idle provider connections close on the worker's tick once no stream runs.
- `leak::recover_in` in both mappers' `finish` turns each well-formed text `<tool_call>` block
  outside a fence or inline span into a `ToolCall` (id `leak-{clock}-{message}-{n}`) and `Stop`
  into `ToolUse`.
- Stable cached prefix: `read`'s description fixed per session, content-hashed fence ids, a
  minute-cached `time:`; adapters set `cache_control`, `prompt_cache_key`, cache retention.
- yi-oauth: PKCE S256 from `/dev/urandom`, a `127.0.0.1` loopback, `login`/`logout`; tokens in
  `~/.yi/providers/tokens/<provider>.json` (0600, tmp+rename), refreshed 30 s before expiry under
  a per-provider flock; profiles are the user's `~/.yi/oauth/<provider>.json`. Settings → Providers
  on the console, desktop and phone lists each login id as `missing` or `already set` with the
  source named, and pastes a key into that store; clients never see the key. Yi ships no client
  id except `cursor`, `openai-codex` and `claude`: `yi login claude` is the Claude Pro/Max subscription login,
  a built-in paste profile stored as the `anthropic` credential (Claude Code's public client, authorize `claude.ai`,
  token `console.anthropic.com`, redirect the console's code page: the user pastes `code#state`, JSON token body);
  an Anthropic turn on that credential sends Bearer, `anthropic-beta: oauth-2025-04-20` and the Claude Code identity
  line first in `system`; a profile file at `anthropic` wins and `yi login anthropic` stays the API-key path.
  `yi login openai-codex` is the ChatGPT Plus/Pro subscription
  login, a built-in `oauth-code` profile (the Codex CLI's public client, `auth.openai.com`, fixed redirect
  `http://localhost:1455/auth/callback`, no port fallback); the `chatgpt-account-id` is read from the id_token
  into the credential's `org` and survives refresh. `yi login cursor` polls `api2.cursor.sh` and a turn posts Connect protobuf
  over HTTP/2 to `agentn.us.api5.cursor.sh`'s agent `Run` method. Text frames are sent on as they
  arrive, a native shell frame runs bash, and the stream closes when the session aborts. The model
  list is that account's `AvailableModels`, cached under `~/.yi/catalog`; a typed id still runs
  when the file is absent. A profile file at the same id still wins.
- Recommender: `yi models refresh` fetches OpenRouter's Artificial Analysis benchmarks, the
  previous day's rankings and the tool-calling ids into `~/.yi/catalog/benchmarks.json`, only when
  asked and at most once per 10 minutes; `yi models recommend` scores that snapshot offline per role
  ([`ROLES`](../crates/ai/src/recommend.rs): exponent, intelligence floor, context floor, token mix)
  as `intelligence^exponent / blended $ x popularity` (popularity at most 1.03), prints high (most
  intelligent), medium (best score) and low (cheapest above the floors) with their arithmetic, the
  CC BY 4.0 citation, the snapshot's age and what was left out, and applies nothing.
- Owner: [`crates/runtime/src/provider.rs`](../crates/runtime/src/provider.rs),
  [`crates/ai/src/`](../crates/ai/src/), [`crates/oauth/src/`](../crates/oauth/src/)
- State: `models { primary, summarizer, advisor, classifier, selector, webSearch }` and
  `webSearch { engine }` in `~/.yi/config.json`
  ([`config.rs`](../crates/types/src/config.rs)); classifier off until named;
  [`RetryPolicy`](../crates/ai/src/retry.rs). Shapes: [`model.rs`](../crates/types/src/model.rs).
- A side model lands with the main-model request it deletes or the capability it buys, judged on
  complete-task cost with its `side:*` usage counted, and it answers an id, a range or an
  abstention, never tool arguments: a fast stage that fires often and deletes nothing only adds
  cost (HarnessMM's Substitution Paradox).
- Settled by: D34, D57, D128, D191, D197, D231

## 6. Prompt
The system prompt is a table of ranked slots plus a yard of fenced external text, owned by an
extension `Host` whose synchronous extensions turn session events into effects.

- `PromptState::assemble` joins three blocks with `SYSTEM_BLOCK_SEPARATOR`: ranks ≤ `Doctrine`,
  ranks > `Doctrine`, the yard. `ext::install` attaches identity, doctrine, `delegation` (Doctrine
  rank, only when `can_delegate`), the permission-mode
  fragment, user system text and schema instruction (text compiled in from
  `crates/runtime/src/prompts/`); a headless ask (`yi ask` or bare prompt words) with no terminal on stdin also attaches
  `unattended` (Mode rank): nobody answers, hidden checks grade the task text, a check per
  requirement, one verifier cell before stopping. Then it registers `project-resources` (skills catalog), `pack`
  (`lang-rust`, `~/.yi/extensions/*.json`), `orchestrate` (only when `ExtOptions::can_delegate`, which a
  child gets while its own depth is below `max_depth`; one the depth cap stops from spawning is
  never sent the protocol), `plugins` (the card of each plugin found,
  §17.1), `route-telemetry`, `memory`. With `memory.importClaude` on (the default) the
  memory extension first imports the Claude Code memories of the working directory into the
  repository store and `~/.claude/memory` into the global one, tagged `source: claude`, never
  writing into `~/.claude` (docs/memory.md).
- Yard text never enters a slot. It renders as `<<<yi-external <id> source="…" trust="…">>>`,
  `<id>` = first 16 hex of the text's content hash; `<<<` is escaped, control chars stripped.
  Project instruction files (`AGENTS.md`, `CLAUDE.md`; 48 KiB each, a pair equal but for whole-line
  HTML comments and the leading, trailing or doubled blank line a removed comment leaves behind
  rides once, the granted one if either is; a file whose bytes are `HEAD`'s blob is
  granted) and project skills render here. Project
  packs load only when `~/.yi/trust.json` (`yi trust`) grants their content hash.
- The table persists as `custom{ext_state2}` when an extension changes it: the build's own slots
  (the ones attached before the session starts) as rank, name, SHA-256 and bytes, every slot an
  extension attached and the yard with their text, a slot attached after the first request
  marked `late`. Older builds read only the v1 `custom{ext_state}`, so they keep their own build
  slots. A resume reads the newest of either, rebuilds the build's slots from the running build,
  so its mode, identity and doctrine are current, and re-attaches the recorded ones it lacks; a
  late one rejoins the late set, not the prompt, since the transcript carries it. A v1 snapshot
  carries text for every slot and restores the same way. Within one process the first request's
  bytes stay frozen, and only the loop's read freezes them.
- The environment block is a `host_user` message appended per request by `transform_context`,
  never stored: `cwd`, `files` (20), `landing`, `todos`, `time` (per minute), `deadline`,
  `platform … · host <line>`, `model`, `context`, `kernel`, children. `host` comes from
  `host::probe_at` (DMI, cpuinfo, container markers, SSH, WSL), probed once; SSH is re-read.
  The `cwd` line's git counts (`environment::GitSummary`) are read when a shared generation
  moves at a run's start and after a `bash`, `edit`, `write` or `ipython` call or a `grep` that
  `applied` a rewrite ends, not per request or after a lagged broadcast replay, and a failed read
  is retried; a change made outside Yi or by a same-tree child mid-run shows later. The review
  pane's git reads live in `environment`.
- Reminders fire on evidence: `orchestrate` attaches silently at turn end only after an edit and
  more calls than its lever; `edit_before_read`, `files_matched`, `failed_check_after_edit` remind.
  `RuleEngine` reads `~/.yi/rules` and `.yi/rules` (none built in). A `yi://skills/` hint answers
  only a message the user typed, placed right behind it: ≤ 2 a message, a typed `$name` always.
- Next-step lines: `affordance::render` over the compiled-in `graph.json` walks 2 hops from the
  last call over edges whose condition is `always` or a host-asserted fact from the closed
  `PREDICATES`, by weight, ≤ 2 `next:` lines (3 for `todo`). `Graph::check` bounds edges (400),
  out-edges (8), guidance (160 B), and forbids self edges.
- Levers: tunables are read via `levers::get()`, `DEFAULT` unless `init` (first statement of
  `build_session`) loaded `YI_LEVERS`, read only with `--eval`; a bad file is `refusal:config`.
- Skills catalog: `window × 4 / 50` bytes, clamped 8-32 KiB; descriptions clip to 120, then 60
  characters, then names fold into `+N more:`. The request budget is §7.1.
- Owner: [`ext/`](../crates/runtime/src/ext/mod.rs), [`env`](../crates/runtime/src/environment.rs),
  [`rules`](../crates/runtime/src/rules.rs), [`affordance`](../crates/runtime/src/affordance.rs),
  [`levers`](../crates/runtime/src/levers.rs), [`host`](../crates/runtime/src/host.rs)
- State: `Rank { Identity, Doctrine, Mode, Lang, Protocol, Tool, User, Catalog, Schema }`, `Slot
  { rank, name }`, `Trust { Granted, Untrusted }`, `PromptState { slots, yard }`, `Event {
  SessionStart, PromptSubmitted, ToolCall, ToolResult, TurnEnd, Usage, Compacted }`, `Effect {
  AttachFragment, DetachFragment, AttachExternal, Remind, Record }`.
- Shapes: [`graph.rs`](../crates/types/src/graph.rs) (`Graph`, `Edge`, `Relation`, `Predicate`).
- Settled by: D138, D139, D187, D188, D196, D209, D219, D220, D231, D289.

## 7. Tool
A `yi_tools::Tool` adapted to the loop's `AgentTool`; the set is fixed at session build.

### 7.1 Table and trait
| Read | Write | Exec | Ledger |
|---|---|---|---|
| `read`, `grep`, `get_context`, `ask_user`, `annotate`, `advise`, `web_search` | `edit`, `write` | `bash`, `ipython`, `wait` | `plan`, `todo` |

- `wait` (`on`, `until`, `for`, `hold`) waits on a background job (`job`, `job://N`), a probe (`exec://<command>?every=30s`, met when `until` holds or it exits 0), a path (`file://`) or the clock (`clock://in 2m`, `clock://at <ISO time>`). It ends the turn (`terminate`) and the wait's end starts the next one: a job through its own wake, a probe or a path as a watcher no todo owns, with a limit (`for`, one hour unset) that ends it as `timed_out`, and the clock as a job that wakes and touches no todo. `hold` (5-300 s) keeps the turn open instead, and a session whose process exits when idle (`RuntimeWiring.exits_idle`) always holds. The `job`, `kill` and wait-only arguments of `bash` are unchanged.
- `builtin_tools_with` builds `read edit write grep bash get_context`; `session_tools` adds exec
  tools from `~/.yi/tools` (`--schema`, JSON on stdin, exit ≠ 0 is an error); wiring pushes
  `ipython`, `advise` (root only), `annotate`, `plan`, `todo`, `ask_user` and `wait`, and `wire_search` adds `web_search` when
  its provider is registered and gates its skill catalog entry on the same availability.
  `show` (address, strength `peek`/`tab`/`front`) is pushed only for a session whose client set
  `_meta.yi.shows` on `session/new` or `session/resume`: it sends that client `_yi/show`
  (§17.2) and tells the model what the client answered, or that no display did within five
  seconds; a session of a client that cannot show never carries its text.
  `check_request_budget.py` prices system block plus tool table against a shrink-only baseline
  and locks each tool's text and sha256 in `tool_surface.json`;
  a PR whose lock change only removes whole sentences from a key's old text owes no claims ledger.
- `yi tool import just [recipe ...]` writes one exec tool per recipe of the project's justfile
  into `~/.yi/tools`, from just's own `--dump --dump-format json`: the schema is the recipe's
  parameters (a default makes one optional, `*` and `+` a variadic array) and its doc comment the
  description. Every recipe stays `exec`; `yi: skip` and a `[private]` recipe are left out, and a
  built-in's name is refused by name. Each wrapper's marker line names its justfile and recipe, so
  a rerun rewrites only what changed and removes the wrappers it wrote for recipes the justfile
  dropped, never a hand-written tool. A name another justfile's wrapper holds refuses the import.
- Deferred guides: the table is byte-constant for a session, so the documentation is deferred,
  never the tool. `advise`, `edit`, `annotate`, `answer`, `get_context`, `plan`, `todo` and `ask_user`
  carry a summary, their full schema (`plan` without field prose below the top level) and
  `read("yi://tools/<name>")`, which serves the whole guide; `read`, `grep`, `bash`, `write`
  and `ipython` stay whole. An edit refusal names the address. There is no dispatcher tool.
- `Tool { name, description, schema, kind, kind_for, freeform, irreversible, validate, preview,
  execute -> ToolOutput }`. `kind_for` decides per call; Read runs parallel, the rest sequential.
  The adapter runs rule check, reviewer wall, permission gate (§8), next-step lines (§6).
- Owner: [`tool.rs`](../crates/tools/src/tool.rs), [`tools.rs`](../crates/runtime/src/tools.rs).
- State: `ToolKind { Read, Write, Exec, Ledger }`, `ToolContext { cwd, cancelled, recovery_dir,
  auto_background, sandbox, deny_read, call_id }`. Settled by: D117, D137, D188.

### 7.2 Editing
Views are `N:TEXT` under `[PATH#TAG]`, `TAG` = 4 hex of xxh32 over trailing-ws-stripped text.
Ops: `PUT N.=M:`, `PUT N*:`, `PUT <N:`, `PUT >N:`, `PUT >N*:`, `@name` pastes, `CUT`, `REM`,
`MV DEST`; body rows `+TEXT`. Stale numbers remap with a `rebased` warning; a cited line that
changed is rejected. A header one stray mark from valid is repaired, with a warning, only when
every one-mark deletion that parses names the same op. Three no-op edits in a row refuse.

- Owner: [`hashline/`](../crates/tools/src/hashline/mod.rs). Settled by: D117, D237.

### 7.3 bash and jobs
The interpreter is `bash` if `command -v bash` succeeds, else `sh`, probed once. Timeout 300 s
default, 600 s cap. A job poll or `kill:true` reaches only the calling session's jobs; a bare poll
chooses that session's newest. Per owner, LRU eviction keeps at most 32 announced results and
protects the 8 newest jobs. Pending, poll-held and completion-queued results are never evicted.
Session retirement kills its running jobs and removes all its registry entries. It also ends
its kernel, the programs that kernel's cells started, its browser pages, its secret helper, its
children however they ended, and its boxes, which an unload only stops. What wires a session to its
services holds it weakly, so a retired session is freed.
A worker that is told to end stops its turns, refuses new jobs and children, ends its jobs, and
then ends kernels, children and lanes side by side, all inside 15 s of its own counting.
A running poll shows bounded live output and names dropped bytes, the absolute produced total,
the live and view caps, and a recovery call. `is_error` = exit ≠ 0 or cancelled. Output ≤ 8,192
bytes is whole; past it, cargo and test runners (`go test`, Python `-m pytest` or `-m unittest`)
with `-v`, `--verbose` or `--nocapture`, git with `--porcelain`, and ls with `-la` stay whole;
`-C` bypasses nothing. Other output is stripped of ANSI, compressed and filtered (cargo;
grep/rg/ag 60 lines, 3 a file; else head 80/tail 40), kept only if shorter. Runs of passing-test
lines become one counted row, and a line naming an error or failure in the cut middle is kept
with 3 lines either side, 60 at most (`SIGNAL_ROWS`).
With `models.selector` named, the lines of a cut output's full text (at most 4,000) that the cut
does not show, never a passing-test line (the reducer's `is_pass`), go to that model in concurrent parts of 300 (`PART_LINES`), numbered as in the full output, and each answers 1-based line ranges
only; within 5 s the unshown lines it names follow the cut verbatim under a row naming it, else a
row says it gave none (`side:select` books each part's cost); a part holds to 200 / parts lines and one
that gives none is named in the row; nothing left out asks nothing. Lossy output is tee'd, secrets redacted line for line, to the family board's
`spills/`, kept until `yi sessions rm`, and ends `[full output: <path>]`; with nowhere to tee,
raw text returns. A contained call runs under
Seatbelt (§8).

- Owner: [`jobs.rs`](../crates/tools/src/jobs.rs), [`reduce.rs`](../crates/tools/src/reduce.rs).
- Settled by: D161, D221, D340.

### 7.4 read
`path` is a file, directory or glob; `find`, `offset`/`limit` (2000 lines), `ranges`, `pages`
select; byte budget 50 KiB floor, 512 KiB ceiling. A head with a zip, OLE2, `%PDF-` or `{\rtf`
marker goes to the kernel venv's converter; the Markdown lands read-only in `~/.yi/converted/`,
refused by `edit`/`write`; csv is never converted. The description names the pinned wheel's
formats, venv built or not.

- Owner: [`document.rs`](../crates/tools/src/document.rs). Settled by: D171, D231.

### 7.5 Loud caps
Every cap that shrinks a model-facing view is named at the cut as a `[…]` row: kept/total, the
cap's name and value, the call that gets the rest. A window or filter the model asked for is not
a cap. Rule: [`.ruler/045-loud-caps.md`](../.ruler/045-loud-caps.md); test:
`every_cut_view_names_its_cap` in [`tools.rs`](../crates/tools/tests/tools.rs).

### 7.6 MCP CLI
MCP is a CLI, never a tool. `yi mcp` runs one-shot: `connect <server> @s`, `close`, `restart`,
`login`, `logout`, `grep`, `skill`; per session `tools-list|get|call`, `resources-list|read`,
`prompts-list`, `ping`. It speaks JSON-RPC itself, only yi-cli depends on it, `mcp.enabled` gates
it. A bare name resolves in `~/.yi/mcp.json`, `.mcp.json`, `.vscode/mcp.json`, `.cursor/mcp.json`.
The kernel shells out: `rlm.mcp.list_tools|call_tool|reload|close` run `$YI_BIN mcp … --json`;
`connect` alone goes through the host, from `~/.yi/mcp.json`. A stdio server starts in `~/.yi`,
outside every sandbox's writable roots, so its command is an absolute path or on `PATH`.

- Owner: [`mcp-cli`](../crates/mcp-cli/src/lib.rs). Settled by: D36, D71, D296.

### 7.7 Checkpoints
A shadow gitdir `~/.yi/checkpoints/<xxh32 of project>/`, the project as work tree, one lock per
gitdir. `capture` = `add --all` + `write-tree`. `restore` moves only the paths in the turn's
start-to-end tree diff (`--no-renames`); a path changed after the turn is kept and named; a start
with no paired end restores unscoped and says so. Turn start and end capture into
`custom{checkpoint}`; `/undo` and `yi undo` restore the last turn start. Without git, a no-op.
A person's save writes the content before and after it into the same store, each as a tree of that
one file, and names the two in `custom{file_saved}` (`FileSaved{path, was, now, root, at}`, `at` taken under
the drafts' lock, which orders two people's saves), so the sweep below is its retention too; it takes no store lock, so no save waits for a capture. Main brought
into a chat is one `custom{merged_in}` (`MergedIn{root, was, now, at}`, the repository's own trees either side of
it), so a turn that was open meanwhile is not named for it and git's commit is its one row. The store
is its owner's alone (0700), and one an older Yi left open is closed when it is next opened. A file's timeline ([`timeline`](../crates/runtime/src/timeline.rs)) is read from
these records and `git log --follow` when asked for, and stores nothing.
A note one Yi leaves another on git's settings (`~/.yi/seals`) goes after 30 days. Each program a Yi starts has a row in `~/.yi/runs`, which that Yi holds the lock of, and the folder of a test run goes with its row. What a dead Yi left is ended and its rows removed by the daemon, as a worker ends, at its own start and every hour, and by any other Yi as it starts; a row that cannot be read is left alone. A shadow gitdir whose project has been gone 7 days is deleted, renamed aside first so a cut-short
delete never leaves a half repo; a project that cannot be stat'd, or whose nearest surviving ancestor is a mount
root (`/Volumes`, `/mnt`, `/media`, `/run/media`: an unmounted volume), is kept. A live project's repo is never deleted, only `git prune`d at 30 days once idle an hour,
which keeps every younger capture and the objects it names: captures write no ref, the shadow
index roots the newest, and each capture refreshes its tree's mtime because `write-tree` hands
back a cached tree untouched. The sweep is [`retention`](../crates/runtime/src/retention.rs):
about hourly behind `~/.yi/retention.stamp` from session start and from the daemon, and on demand as `yi gc` (a
preview) or `yi gc --fix`, one `kept of found, removed, trimmed` line per store that holds
anything, with the reason under it where something could not go. The rows that read every
transcript or ask git about each tree run once a day (`~/.yi/retention.day`).

Each row asks first whether an entry is alive and then how old it is, and keeps what it cannot read:

| Store | Goes when | Idle |
|---|---|---|
| Checkpoints | the project is gone; else trimmed, unless nothing was captured since the last trim | 7 days |
| Children's trees and the files beside them | no lock, and the repository is there; the work goes to its branch first | 1 hour; a file beside no tree, 7 days |
| Lane slots | no lock, `main` has the work, and git ignores nothing in it but build folders | 14 days |
| Lanes of a merge a plan was trying | no lock, and the plan is closed | 1 day |
| A session's kernel, board, mail and clocks | no transcript has the id, and no process holds the board | 7 days |
| `rlm-<pid>` | the process is gone and no transcript is in it | 30 days |
| Drafts | the file says the same | 30 days |
| Installed `uv` and language servers | a later version has been here as long and nothing runs this one | 30 days |
| Language server caches | no lock | 30 days |
| Drawn pages, traces, compiled debug programs | | 30 days |
| Exports | | 7 days |
| What a process was making or listening on, named by its pid | the process is gone | 1 hour |

A root session holds its board by a shared lock on the folder. Transcripts and a session's spills
have no other copy, so no row takes them: they go with the session, by `yi sessions rm` or the
app's delete, which are one function. `yi gc` says and never removes the `yi/<id>` branches here,
the lane pools and children's trees whose repository is not where it was, since it may be renamed or
on another machine, the Docker images and the total size of the transcripts.

- Owner: [`tools`](../crates/tools/src/checkpoint.rs), [`types`](../crates/types/src/checkpoint.rs).
  Settled by: D248.

### 7.8 Skills
Roots `{.yi,.ruler,.agents,.pi,.claude}/skills` under cwd, then home; an applicable project
skill shadows a home one, and an inapplicable override does not hide it. `<name>/SKILL.md` is
walked 2 levels. The catalog lists every repository skill and every `~/.yi/skills` skill, but
another home-root skill only when config `skills.global` names it; `read("yi://skills")` uses
that same configuration and the actor's read wall. A child is sent no catalog: one line points it
at `read("yi://skills")`, and a second names each skill its parent read; a reader with no `read`
is sent neither.

Frontmatter is read at discovery. A skill carries phrases in `match_phrases:` (rows of
`label: phrase | phrase`) and in the older `trigger:` list, and one matcher reads both, for every
`skills.routing` mode and for `yi debug skills`. A phrase matches a line of a typed message when its
words appear in order with at most two others between them; filler words (`memory::rank`'s list,
less `not`, `no` and `just`) are not counted, most word endings are ignored, and a typed word of five
letters or more may be one letter off. A phrase with one meaningful word, such as `ship it`, needs
its filler beside it, and one with punctuation, such as `error[E`, or in a script that puts no
spaces between words is searched as text. The fullest match comes first; an even one goes
to the repository's skill, then Yi's own, then another bundle's. A message the rewriter polished is
matched, `$name` included, on the words kept under "My words, verbatim:" alone. A skill whose plugin or source checkout
is missing, or whose file the session's wall covers, is never pointed at by a phrase.

Every skill in this repository carries 12 to 24 phrases, three at most of one word and no two that
match the same words, and in `near_miss:` four or more sentences that share a word with them and
want something else, none of which may fire a phrase of its own skill (`request_budget`). Yi itself never reads `near_miss:`. The `har*`
copies are exempt because their source is another repository.

A match is a pointer: `Relevant: yi://skills/<name> (matched "<phrase>")`, at most two a message
with the rest named, once a session per skill. `skills.routing` defaults to `pointers`; `preview`
loads the authorized body of an explicit `$name` instead, and `auto` also loads a skill marked
`auto-load: true` when a line of the message is one of its phrases and nothing else, and no rival's.
Bodies fit within 8192 bytes including their envelope, and authority is checked again at delivery.
`yi debug skills --match` prints what an unwalled session here would add behind a message, and
`--replay` does it for each distinct message of a file.

The catalog clips each description at 60 chars, `read("yi://skills")` serves every listed skill
with its whole description (32 KiB, then names past a cut row), and `read("yi://skills/<name>")`
serves the manifest. Bundled skills are authorized by their release digest. A home or project
skill needs a grant for its exact manifest revision through `yi trust skill <name>`; revoke it
with `yi trust revoke-skill <name>`. The rewriter uses the same authorized-body path. Bundled:
`skills/yi` (`just install-skills`), and Python skills `attach-image`, `compact`, `goal`, `memory`
shipped in the binary for the kernel venv. A plugin's skills (`yi plugin add`, §17.1) are read the
same way but never listed: one Yi skill points at them (`skills/yi/ripwire`), and its `requires:
ripwire` lists it only while that plugin's skills are installed. A skill written for one
repository says `within: <path>` and is listed, matched and read only where the repository holds
that path. `read("yi://skills/<name>/<file>")` serves a file beside a skill's `SKILL.md`; a path
that would leave the skill's directory is refused.

- Owner: [`skills.rs`](../crates/runtime/src/skills.rs), [`matching.rs`](../crates/runtime/src/skills/matching.rs), [`rules.rs`](../crates/runtime/src/rules.rs). Settled by: D139, D290, D292, D829.

### 7.9 Web search
`web_search` answers current public questions through a synchronous `SearchProvider` in yi-ai.
When an Exa key resolves from `EXA_API_KEY` or `yi login exa`, `ExaSearch` posts `https://api.exa.ai/search`
with highlights and the current per-query fields; a refused key fails loudly and does not fall back.
The key is resolved on each call, so a login mid-session is used on the next search.
With no Exa key, `SideSearch` makes one non-streaming completion with a 120 s read and write timeout, and its
dialect follows the search model's provider, so no provider is the default and none is required:
`openrouter` sends one `openrouter:web_search` server call with Exa as the engine, `anthropic`
sends `web_search_20250305` and reads its `web_search_tool_result` blocks and text citations,
`openai` sends the Responses API a `web_search` tool and reads its `output_text` annotations, and
`google` sends `tools: [{google_search: {}}]` and reads its `groundingMetadata` chunks.
Citations are also read from the markdown links in an answer, so a provider that searched through
prose still cites rather than failing as malformed. `models.webSearch` names the model; unset, the
primary model is used when its provider has a dialect, and otherwise search stays off with one
warning naming the setting. A credential for that provider registers the tool; without one, its
schema is absent. A provider with no dialect (`cursor`, `kimi`, `antigravity`, `fireworks`, `faux`) is refused by
name when `models.webSearch` names it. Root and full-child sessions inherit the
provider; readers and workers keep their tool filters. `webSearch.engine` and `mode` apply on the
OpenRouter route, and on the other two the engine reads as the provider that searched. Proxy and
`routing` config reaches the search request, with the provider object omitted on a custom base URL
just as for a streaming request.

Arguments are `query` (non-empty), `count` (1–25, default 5), optional domain allowlist,
`excludeDomains`, `publishedAfter`, `publishedBefore`, `objective`, `maxAgeHours` and `mode`
(`lite|auto|deep-lite|deep`, default `auto`; legacy `instant`, `fast` and `deep-reasoning` still
validate). Deprecated `livecrawl`, `useAutoprompt` and `category` are refused. There is no `recency`
argument. The result is one untrusted fence with the answer and numbered citations. Each excerpt is
capped at 4,000 characters and the whole result at 12,000 characters, each with a loud kept/total
row and a narrower-query continuation. Details name provider, model, engine, mode, citation count,
dollar cost, duration, search count, upstream host and request id. Token and dollar usage reaches the tool result and
is booked once in the ledger, live total, alerts, telemetry and rollups, including an HTTP 200 whose
citations or counters are malformed. HTTP failures keep only status and reason, never the remote
body. Missing credentials, malformed bodies and zero citations remain distinct tool errors; the key
never enters arguments, output, details or errors.
The tool is `Read` with `irreversible` false, so Ask, Auto and Yolo never prompt. The offline
journey is `web_search_offline_citations_and_cost`.

- Owner: [`search.rs`](../crates/ai/src/search.rs), [`exa.rs`](../crates/ai/src/exa.rs), [`web_search.rs`](../crates/runtime/src/web_search.rs).
  Settled by: D34.

## 8. Permission
A pure `decide` over the call, mode, rules, grants and catastrophic context, then a terminal
execution or refusal at the broker.

- Modes `Ask`, `Auto`, `Yolo`, `NoClip`; default `permissions.mode`, else `Auto` (`--confirm`, `--auto`,
  `--yolo`, `--noclip`); one prompt fragment each. Order: catastrophic
  (every mode), write scope (every mode), configured deny, session rule or grant, configured
  allow/ask, credential-store deny/ask (every mode), mode; `Yolo`
  skips configured asks, so it never asks past a credential store. Commands are decided per segment; an unparseable
  command is its own input. Auto never emits a permission request or waits for a person, interactive
  or headless. Its state machine is `Static Allow -> Run`, `Uncertain -> classifier -> Run (contained)
  or Refuse`, and everything else `Refuse`. Destructive, host-needed, credential-suspicious,
  protected, held and client-owned calls get no classifier-approved host route. `Ask` keeps the
  person, delayed confirmations and grants; `Yolo` keeps its existing allowances.
- What Yi keeps in macOS's keychain (`yi.secret.*` and the MCP logins, `yi-mcp`) may be read by any
  program of the person's, through the keychain's own tool: an item only `yi` may read has macOS ask
  the person at every agent's read. A command that has that tool name one of these items, dump the
  keychain, or take the first item there is, is denied as a named credential store is: in every mode
  but `Yolo`. A cell is judged for it in `Ask` and `Auto` alone, since `NoClip` judges none for a
  store. The text is what is judged: a script file, a name built as it runs, or another program that
  asks the keychain is not seen. So an agent can read a kept value in `Yolo`, and by a script outside
  the sandbox. Yi masks one its session has read.
- `NoClip` drops the sandbox and the questions: a command runs on the host with the network open. It
  keeps Auto's denials (the catastrophic list, a named credential store, gate rules, configured
  denies, the armed-command gate); what Auto would only contain, such as `grep -r KEY ~`, runs, so a
  determined command can read a key. A holder given a wall or a write scope keeps it, and its
  commands stay in the sandbox, in every mode but `Yolo`. A container session's shell commands stay
  in its container and its file tools write only inside its folder, but Python in a cell runs on
  this machine in the kernel's sandbox; the user's own tool programs run on this machine with no
  sandbox. A switch of the family's mode lifts no wall, scope or container from a running child.
  `command_destroys_home` refuses a shell command, a cell or an armed command that deletes or moves
  the home folder, one above it or one kept whole, in the common spellings, a child's read from its
  own folder. It guards against mistakes and is no security boundary: a script file, a path built at
  run time, `git clean`, `rsync --delete`, a listing piped to a delete after a bare `cd`, and a
  one-line program that finds home another way pass it, among others. A delete in one command with
  any mention of home, its parent or a kept folder is refused too, much as Auto does. The kernel
  keeps its sandbox. Neither `permissions.mode` nor a daemon's flags accept the mode, since an agent
  working in the home folder can write those files. Each session a `--noclip` console opens gets it,
  one already going too, and keeps it after the console quits, until it is changed or the daemon
  unloads the session; it comes back in the daemon's own mode.
- A refusal carries `why`, `recoverable_by` and `remedy`. `agent` means the model can apply the named
  rewrite once, such as splitting a compound or moving a write under the tree or tmp. `operator`
  means stop that operation and report the exact rule, pin repair or other action; the model never
  edits its own permission configuration. An allow-rule remedy appears only when the rule can name
  exactly that call and change its verdict, never for a protected path or a pathless non-bash tool.
- Three consecutive policy refusals in one turn trip the refusal circuit-breaker. Tool, proxy and
  outbox refusals count; an allowed call or a new turn resets the count. The third refusal marks the
  last word due, the loop's ordinary-answer path honors it as well as its tool-call path, and the
  turn ends with the outstanding remedy. A batch still stops at its first failed call, so only a
  read or a search after the tripping call executes.
- `git_dirs` reads `.git`, `gitdir:` and `commondir` with bounded reads, trusting a pointer only
  to a `HEAD`; catastrophic matching covers every spelling and reads through wrappers.
- `yi ask --scope GLOB` (repeatable, relative to the working directory; `yi acp` takes it for every session it opens) keeps a command rule per glob,
  never journaled, so a child inherits it and `--continue` opens unscoped. A call that writes inside
  the tree must name only paths a glob names, itself or by a directory above it, else it is denied in
  every mode, yolo too, naming scope and path. Judged: `write`, `edit` (`MV` destinations too),
  `grep` with `apply`, and the unquoted redirects of a shell command. A relative redirect after a
  `cd`, `pushd` or `popd` is refused, the shell's directory never interpreted; the word is assembled
  as a shell assembles it, quotes and escapes folded into it, and read at command position. The same
  `wraps` vocabulary as the other command checks reads past wrappers, keywords, flags, assignments
  and numbers, never inside a longer word or in argument position. An absolute redirect target is
  judged as written.
  Not judged: what a program writes (`tee`, `cp`, `cargo`, a kernel
  cell), one in quotes or built by expansion, and paths outside the tree, which the sandbox bounds.
  In-place editors share one operand reader: a `sed` expression is data, not a path, while `-f` and
  `--file` name script files. Parsing is preflight UX and obvious-deny detection, not the security
  wall for interpreters or expansion.
- Auto does not remember a contained failure as a later question or widen its profile. Its first
  result names the refused path, `recoverable_by: agent`, and the workspace/tmp rewrite. Ask keeps
  the remembered path and program+verb escalation. "Always allow" there keeps a `Grant` (directory,
  tree root, program+verb), in memory, <= 1024 rules.
- Sandbox: Seatbelt `/usr/bin/sandbox-exec` on macOS; on Linux `yi __contain` applies Landlock, where
  reads are a named list, a denial is its siblings, the git files below are compared and put back
  before each host git rather than denied, and the network is open (#602). Writable cwd, a main checkout's git dir or
  a linked worktree's admin dir, `objects`, own branch and stash, minus
  `hooks config config.worktree info commondir gitdir objects/info/alternates` in each git dir and
  submodule, `<git>/worktrees` and `<git>/modules` closed whole (a lane keeps its own admin dir and
  the module dirs it already has), a `.git` that is no directory; session dir, tmp; reads deny the credential stores the read gate
  refuses (`~/.ssh ~/.gnupg ~/.aws ~/.kube ~/.docker ~/.yi/mcp/tokens ~/.yi/providers/tokens
  ~/.yi/oauth ~/.yi/seals ~/.yi/runs ~/.config/{gh,fgj,gcloud} ~/.netrc ~/.git-credentials ~/.npmrc ~/.pypirc
  ~/.cargo/credentials[.toml] ~/.password-store`, `credential_stores`, D323, D324) and the wall's `deny_read`, each
  bound by its resolved path, unwritable, and with its parents inside a writable root
  unrenamable; the kernel and its `bash()` take the wall too; a contained process starts through
  `env -u` for every inherited variable a name heuristic marks as a secret (D324); no
  unix socket (#599), and the only network is loopback, where a per-spawn CONNECT proxy
  decides by host name. Package caches are writable, never `.cargo/bin` or a config. The OS sandbox,
  credential isolation and workspace-only writes are the enforcement boundary, never command parsing.
- Egress allows the seed, `sandbox.egress`, a kept owner grant or yolo first. Auto then gives an
  unlisted domain to the explicitly enabled classifier with its spawn command and port, never a
  person. Allow and refuse verdicts are cached by the full decision-input fingerprint for one turn
  only, reset at turn start, never journaled or inherited; a changed command, task, domain, port or
  route rejudges. A refusal names the exact `sandbox.egress` entry and is operator-only. Ask keeps
  the pending person and holder decisions.
- A lane's git reaches origin through a host-run mirror and an outbox the host forwards. The outbox
  judges actual refs, not command text. Auto refuses trunk, `main`, `master` and tags without asking,
  with no classifier or command-rule bypass: a branch remedy pushes the current lane branch and opens
  a PR, a tag remedy publishes that exact tag in Ask or Yolo. Other refs forward as before.
- With explicit `models.classifier` and an OpenRouter key, Jev's `noul` judges auto's uncertain tool
  calls and unlisted egress domains. A key alone is not consent; setup may offer the role with its
  privacy and cost notice. No setup write or default model is required for deterministic auto. The
  classifier runs headless, returns immediately, and low confidence, timeout, cap overflow, missing
  key or service failure refuses. Approval is per call or spawn and creates no standing grant.
  Input is fixed: normalized command and arguments, route and review reason, project and writable
  roots, protected branches, latest typed user task, last two command identities and outcomes, and
  domain and port where applicable. File contents, diffs, environment values, credentials, fetched
  text and raw tool output never enter. It returns only a verdict and cannot change policy, route,
  grants or remedies. Thresholds remain 0.8 ordinary and 0.9 otherwise. Plan acceptance keeps its
  separate delayed-confirmation behavior.
- Every settled auto review is journaled as a `permission` custom entry without emitting a
  `PermissionRequested`: the ask, the verdict and `classifier` as answerer. Auto creates no new
  `nobody` rows; that variant remains for old sessions and non-auto callers. A user refusal in Ask
  remains remembered (256) so a later classifier answer cannot overrule it.
- Owner: [`decide`](../crates/permission/src/decide.rs), [`sandbox`](../crates/tools/src/sandbox.rs)
- State: `PermissionMode { Ask, Auto, Yolo, NoClip }`, `Decision { Allow, Uncertain, Deny { reason,
  recoverable_by, remedy }, Ask { title, description, reviewable } }`, `RecoverableBy { Agent,
  Operator }`, `Class { Safe, Destructive, Egress, Unknown }`.
- Shapes: [`types`](../crates/types/src/permission.rs). Settled by: D15, D26, D81, D205, D206, D207, D293, D301.

## 9. Kernel
A persistent IPython process per session that reaches the host only through host requests.

- One `python -m ipykernel_launcher -f <connection file>` per session over Jupyter protocol 5.3
  on the pure-Rust `zeromq` crate; frames after `<IDS|MSG>` are HMAC-SHA256 signed.
- It boots on the first `ipython` cell, or in the background at session open under
  `kernel.prewarm` (default true); a failed prewarm is silent and the next cell reports it.
- It runs under the session Seatbelt profile plus `~/.yi/harness` and `~/.yi/mcp`; a cell's
  wall clock is `cell_ceiling`, default 600 s, started after boot.
- Admission (D285): `node.slots` in config, unset by default, bounds live kernels. Unset, a boot takes
  no slot and never waits; the card's own `slots` (`~/.yi/node.json`, the cores less one clamped
  1..=8) sizes only the warm check pool. Set, a boot first takes one of that many slots, a flock on
  `~/.yi/node/slots/<n>.held` that the kernel's process monitor holds until the process is
  reaped, so any exit, a crash or a killed host included, frees it. With every slot held the
  boot waits, cancellable, and the wait and the cell's result both say `node: N of N slots held
  (node.slots=N); this kernel waits for one` with each holder's pid and directory; a prewarm
  never waits. A kernel whose family already holds a slot shares it and never waits, so a parent
  cell awaiting its child cannot deadlock the node; the family fuses (§11) bound what shares it.
- A host request is a comm on target `host.request`, dispatched once per comm id; the reply
  rides the control channel as `{status: "ok", ..}` or `{status: "error", error}`. An
  unregistered verb answers `host request type "X" is not available in this session`.

### 9.1 Bootstrap
- `python/yi_runtime` and `python/skills` ship deflated in the binary, unpacked on a new stamp.
- Toolchain: `uv` on PATH or `~/.local/bin/uv`, else `~/.yi/uv/<version>/uv`, else `python3`
  3.11 to 3.14, else the pinned uv (`uv_install::PINNED`, a sha256 per target) downloaded and verified.
  uv builds on the first `python3`, `python3.13`, `python3.12`, `python3.11` in that range, else
  its managed 3.11: `dill` 0.4.1, the newest, cannot pickle a function on 3.15.
- The venv `~/.yi/kernel-venv-<8 hex>` is keyed by `RUNTIME_READY_CHECK`, the extras and that range;
  `.bootstrap-version` holds the runtime identity (sha256 over the package and bundled skills),
  and a mismatch rebuilds it under the bootstrap lock; `YI_KERNEL_VENV`/`YI_KERNEL_PYTHON` override.

### 9.2 Host requests
`HostRegistry` maps a verb to an async handler; every registered verb, by owner in `runtime/src/`:

| owner | verbs |
|---|---|
| `kernel.rs` | `exec.spawn/tail/poll/kill/release` (the `bash()` handle) |
| `wiring.rs`, `memory/mod.rs`, `history.rs` | `fetch`, `history.grep`, `history.search`, `compact.run` (schedules only), `compact.status`; `memory.save/read/search/forget` |
| `subagent.rs` | `rlm.run` (returns at admission), `rlm.result/wait/status/list_subagents/delete_subagent/merge_worktree/discard_worktree/find_models`, `model.info`, parent-side `agent_message.send/request/list_agents` |
| `mailbox.rs`, `lease.rs`, `subagent/service.rs` | child-side `agent_message.send/request/list_agents`, `rlm.receive`; `rlm.interrupt`, `rlm.revoke`; `rlm.service` |
| `schedule/mod.rs`, `goal/mod.rs`, `plan/mod.rs`, `plan/request.rs` | `rlm_heartbeat.list/create/update/delete`; `goal.get/create/update`; `plan.op` |
| `place.rs`, `place/` | `place.up/exec/put/get/net/logs/start/stop/restart/inspect/stats/top/kill/signal/down/list`: microVMs the host starts and owns outside the cell's sandbox, typed requests only, a person's yes before a box widens its access, removed with the session; `place/hosts.rs` holds the `hosts` config and the default host `/host` picks |
| `kernel_tools.rs` | `tool.list` (the session's table, `ipython` and a root's `ask_user` named as excluded), `tool.call {name, args, cell}` |

- `tool.call` runs the session's own adapter, found at call time, so rules, wall and broker judge
  each nested call on its own arguments as they judge a model's. Calls keep the loop's order
  through one read-write lock: reads share it, every other kind takes it alone, since the loop
  orders them only by awaiting. It answers only a call whose `cell` (the execute request a
  `pre_run_cell` hook put in a context variable, which tasks inherit) is the request the agent's
  `ipython` cell holds the kernel as, recorded when the kernel takes it: a task that outlived its
  cell, even while a later cell runs, a call after an interrupt, a call naming no cell, or a cell
  typed into the console, even one running while the agent's cell waits, is refused `cancelled`. A failure replies `{ok: false, kind, message, suggestions}`: `unknown_tool`,
  `excluded_tool`, `invalid_input` (also a cell's own `kernel://` read, which would queue behind
  the cell), `refused` (a denial), `tool_failure`, `cancelled`.
- Every call that ran is a `NestedCall` row on its cell's `ipython` result, `details.calls`: the
  files it named, a sequential call's `command`, an `ask_user` answer, never a write's content.
  A read row is kept once per tool and files, a cell keeps 256 of them, counting the rest in
  `callsDropped`, which the summary's `<read-files>` names in a `[…]` row (the paths are not kept;
  the compaction's details carry the count to the next one); every other row is kept. A
  call that finished after its cell closed is `outlived` on a later cell's result, even one already
  open. Compaction's file lists and the todo landed count read the rows, a cell that raised
  included; the landed count skips an outlived row, which an earlier turn started.
- A nested call runs as a program's (`ToolContext::program`, `AgentTool::execute_program`): the
  tool fills `ToolOutput::value`, a `yi_types::tool_value` shape the reply carries beside the
  text and the transcript never holds; a value's `cut` names everything left out (a fuse, a walk
  cap, a wall, binary skips). `grep` returns every hit from `offset` on, up to a 64 MiB fuse of
  file text and 100,000 matches, minting no tags and touching no paging state; `read` the asked
  window, an open one running to the end of the file, up to the same fuses in lines. A program
  read's lines are a program's to edit, never the model's (`Snapshot::program_lines`). A glob is
  its paths, no file opened, up to 100,000; a directory, `edit`,
  `write`, `bash` (streams before the reducer, the job, the polled output), `get_context` (layers
  unclamped), `todo` (the list), `annotate` (the record), an address (the page, and the 1-based
  `nextOffset` the tool takes back), a child's `ask_user`, an exec tool (its JSON) and `plan` (the
  plan document after the op, read back unjournaled) each have one. The line selector never runs.

### 9.3 Python surface
- The preamble binds `rlm` (the module), `mcp`, `fetch`, `bash`. `@_public` builds `rlm.__all__`:
  async `host_request, run, service, find_models, list_subagents, delete_subagent, send,
  request, receive, followup, status, list_agents, wait, plan_op, interrupt, revoke, result,
  merge_worktree, discard_worktree, fetch`; sync `put, get, ls, bash`.
- `yi.tools.<name>(**args)` (or `yi.tools.call(name, /, **args)`) calls `tool.call` and returns a `Result` (`text`, the model's view;
  `details`); it raises `UnknownTool`, `InvalidInput`, `Refused` (widened from plans) or
  `ToolFailure`. `yi.tools.search` pages with a `[…]` row, and names what `excluded()` leaves out.
  `Result.value` reads by attribute or key (`hits.value.matches[0].line`), holding no method a
  key could shadow; `Result.data` is the same JSON for `json.dumps`; both are `None` for a tool
  with none.
- A public coroutine a cell never awaits runs once in `post_run_cell` and prints its value; a
  mail call (`send`, `followup`, `interrupt`, `revoke`) is a task scheduled at the call.
- Blackboard `<sessions dir>/rlm-<pid>/family/`: `rlm.put(name, obj)` writes `<name>.dill` and
  `<name>.json` `{name, owner, at, bytes, type, serializer}`; `get` and `ls` read them.
- Kernel env: `YI_BIN`, `RLM_SESSION_DIR` (sessions dir for a root, the child's dir otherwise),
  `RLM_FAMILY_DIR`.
- Snapshot: `<kernel dir>/<store id>.kernel-state.dill` is an index over per-variable blobs in
  `<store id>.kernel-state.blobs/`; only changed variables are rewritten. Dilled 1.5 s after an `ok`
  cell, flushed on dispose within what is left of the worker's 15 s, restored at boot within 120 s
  or set aside; ≤ 256 MiB, 16 MiB per variable. A pass after a
  cell re-dills only the names the cells' source could change; every 20th cell and the flush are full.
  A variable over the cap stays live and unsaved; a pass that fails is said by the next cell. A boot
  stops when its cell is cancelled or its session ends. A kernel that dies is started again once
  from its save, a child's too, and the restore notice gives the save's age and what ended it. The kernel runs with `cache_size=0`: no `Out`.
- Owner: [`kernel/src/client.rs`](../crates/kernel/src/client.rs),
  [`bootstrap.rs`](../crates/kernel/src/bootstrap.rs),
  [`install/uv.rs`](../crates/kernel/src/install/uv.rs),
  [`runtime/src/kernel.rs`](../crates/runtime/src/kernel.rs),
  [`rlm/__init__.py`](../python/yi_runtime/src/rlm/__init__.py)
- Shapes: [`types/src/kernel.rs`](../crates/types/src/kernel.rs)
- Settled by: D87, D164, D171, D176, D211, D232, D235, D238

## 10. Url and fetch
`Url` is the one reference type; `Resolver` turns one into text and logs every read.

- `Url { scheme, path, fragment }` serializes as `scheme://path[#L<start>-<end>[@<TAG>]]`.
  Whitespace or an empty scheme or path fails the parse; an unknown scheme parses as `External`
  and fetch refuses it. Only `local` and `checkpoint` take a fragment; `TAG` is the whole-file
  xxh32 in four uppercase hex digits, and a live file that differs is refused `Stale`.
- `kernel` and `agent` are `Ephemeral`, the rest `Durable`. The wall (§11) runs first
  (`deny_url` by prefix, `deny_read` by path); `local` stays under the workspace or spill dir.
- A reply is `{url, text, hash, servedBy}`, logged in `FetchLog`, which writes a `fetch` session
  row only when an address's hash moved. `offset`/`limit` page
  `local` by bytes on char boundaries, `history` by entries, `kernel` by chars, adding
  `next_offset` (null at the end); an `offset` alone reads at most 51,200 and says so; a zero `limit`, a non-integer, or another scheme is refused.

| scheme | path | serves |
|---|---|---|
| `local` / `user` | `<path>` / `<n>` | a workspace or spill file, or a folder's names (folders first, a `/` after each; `local://.` is the workspace; an entry `deny_read` or the read gate covers is counted in a `[…]` row, never named); anything else, a pipe or a device, is refused before it is opened / the n-th user-attributed message |
| `kernel` | `<agent>/<var>` | a member's variable: repr ≤ 8192 chars, or dilled into the family dir |
| `plan` / `agent` | `<id>[/<slug>]` / `<name>` | a plan via its journal (§13) / a live child's transcript, else its reap pin |
| `history` | `<agent>[/<entry>\|/tail/N\|/since/<seq>][/custom/<type>]` | a transcript; `self` is the reader's; a root session's id (its file is `<created>_<id>.jsonl` exactly) resolves in any repository; only once no id along the path opens one, a name (its name fact, else its first prompt's title, case aside and spaces read as dashes) resolves in this repository first and then any other, and `<root>/<child>[/…]` a child per level by the name or id its parent's `custom{child}` trail records; a name several sessions carry is refused listing up to 8 `history://<id>` addresses with their repositories; the wall judges the session's id and name as well as the address as written, a history wall turns names and `root/child` off with a `Denied` that says so, and a reader's desk says it opens only itself and its parent |
| `checkpoint` / `mcp` | `<tree>/<path>` / `<server>/<uri>` | a checkpoint-tree file (§7.7) / an MCP resource (§7.6) |
| `git` | `<commit>/<path>` | a file as that commit holds it, walled as the path it names, which is from the repository's top: `./` and `../` are refused; a client's `_yi/read` asks for it and no prompt offers it, since the model has `git show` |
| `family` / `tree` | `<name>` / `<agent>/<path>` | a blackboard sidecar / a member's checkout file, under `deny_read` |
| `yi` | `tools/<name>` / `skills/<name>` / `skills/<name>/<file>` | a deferred tool guide (§7.1) / a skill's `SKILL.md` / a file beside it (§7.8), under `deny_read` |

- Owner: [`runtime/src/fetch/mod.rs`](../crates/runtime/src/fetch/mod.rs),
  [`runtime/src/fetch/schemes.rs`](../crates/runtime/src/fetch/schemes.rs)
- Shapes: [`types/src/url.rs`](../crates/types/src/url.rs)
- Settled by: D98, D164, D213

## 11. Child
A detached `AgentSession` admitted by `SubagentHost` under a lease, a wall and a standing.

- Every child enters through `SubagentHost::admit`; `rlm.run` answers
  `{rlm_child_id, next, name, session_dir, model}` at admission and the run proceeds detached.
- kwargs are a whitelist: `name, description, model, thinking, fork, isolation, deny_write,
  deny_read, deny_url, context, check, deadline_s, tokens, parent_close, role, partition, tools,
  turns, schema`; `description` is its row, and its name when it was given none;
  `fork=all` refuses a model and seeds the child from the parent's view: its cut results rendered
  as the placeholders the parent's own requests carry, never the bytes behind them. `fork=N`
  counts typed turns only, never host notices; both keep what fits from the first cut point
  compaction would take, inside 80% of the child's own route window and under its compaction threshold, behind a `[… fork kept K
  of N` row when that ceiling cut; the seed is appended to the child's transcript, so a
  respawned service keeps it.
- A child's request is made of its brief (D307). `partition` is a list of Urls resolved at spawn
  through the parent's `Resolver` (walled as its reads, `kernel://` refused) and inlined before the
  prompt as numbered lines in untrusted yard fences, 64 KiB of lines at most, cut at a whole line
  with a `[… kept …]` row naming the cap and the rest. A worker spawn that names no `role` is
  `role="reader"` (D308); a service is `root`, and so is a plan delegation unless it
  reads only: spec role `reader`, an accept that is not a command, no isolation, tools within
  `read` and `grep`, and no `kernel://`, `family://` or directory context. That one spawns
  `role="reader"`, its context the partition and its schema (the declared output's, else the
  contract's schema item) inlined; a Writer or a command-accepted delegation stays `root` (#937).
  A `root` child the
  depth cap leaves unable to spawn (its own depth has reached `max_depth`, so every one at the
  default `rlm.maxDepth` of 1) is a leaf: no `orchestrate` protocol, and no `delegation` fragment,
  which holds the working model's delegation rules, Planning's lift rule and the RLM children
  bullet. A reader is a
  question-child: `prompts/reader.md` is its whole system prompt, `tools` a subset of `read` and
  `grep` (both by default), `turns` its request cap (60, at most 200, one pair of numbers for
  every role; the last is the last word, whose tool calls are refused,
  after a `[turns]` note; one turn is one request with no tools), `deny_write` gains `.`, the user's
  gate rules bind it, and it has no extension, kernel, plan, schedule,
  checkpoint or environment block; a fork or an isolation refuses; it counts toward the family cap
  like any child (D341). `rlm.ask(question, partition,
  schema=…)` runs one, reads its result and reaps it; one still working when the wait runs out is
  kept, and the error names the call that reads its answer. A reader compacts as a worker does. Its `schema` is named in its
  question and sent as structured output only by a reader with `tools=[]` or `turns=1` (the turn cap's last word still carries the tools, so a reader that keeps its tools gets the schema in its question and `result`'s check only), strictly only where it closes every object (D309); its
  partition is its own first message, marked `shared_through` when a sibling sent it within 300 s.
- A full child takes `schema` too. Its brief ends with the shape, a schema nothing could be judged
  by is refused before the work, and a last reply that misses it gets one repair turn, asked in
  place under its own tools. It is refused beside `check`, whose answer has its own shape, and
  beside `host`: an answer is checked on this machine.
- The parent's `spawned` line keeps the child's `contract`: the kwargs it was admitted with, less
  the context values its first message carries, the model and thinking they resolved to, and the
  parent's working directory. A service respawns from it, and so can any child after a restart.
- A worker (`role="worker"`, D334) is the same brief with writes: `prompts/worker.md`, the
  project's instruction files and the language packs are its whole system prompt (not the
  permission mode; its wall and broker still bind it), `tools` a subset of `read`, `grep`, `edit`, `write`, `bash` and `get_context` (the first
  four by default). Its writes pass its wall, the broker and the user's
  gate rules as a root child's do, reminder rules reach it, and it compacts. It holds a worker
  slot, may take `isolation`, and refuses `fork` and `check`.
- A supervisor (`role="supervisor"`, #2359) reads one area, plans it and delegates, and never
  edits: `prompts/supervisor.md` and the skill pointer are its whole system prompt, and its tools
  are `read`, `grep` and `plan`. It is a session wired as a root is, cut down to those three: its
  plan is its own (`Actor::Owner` on its own host, in the family's one plan store), so the engine
  starts, verifies and retries its rows as it does a root's, and a row's child sits one level
  under it. Its host's depth cap is `rlm.maxDepth` or two, whichever is more, so the default of
  one still seats a supervisor under a root; one that could spawn nothing is refused at admission,
  as are `fork`, `isolation`, `check` and `tools`. Its run ends when its own family holds nothing
  (a run that ends any other way, or a retired supervisor, closes that family):
  each row's ending is the engine's line, which wakes it, names the product's address even where
  no command judged the row, and carries the row's brief report (a root's line stays one short
  line). It answers once with `{outcome, evidence, warnings, not_done}`, holds a worker slot, and
  its children draw on its lease. A row that is not read-only still spawns a `root` child (#937).
  Under a supervisor a row's red accept command is a warning, not a failure (#2360): the row is
  accepted, its product named, and the line carries `warning: its check is red: …` with the
  command's output, cut at the cause cap with a row naming the artifact that holds the rest.
  A critical contract item still fails its row, and a root's row still fails on a red command.
- The split notice (#2358): `rlm.run` marks each child it spawns with its brief's shape, a hash
  of role, tools, schema and prompt text with the partition left out, and counts the different
  shapes among the parent's live children. The spawn that puts a new one past lever
  `family.split` (4) carries one line in its reply's `next` and in a host notice, naming
  `role="supervisor"`. It never refuses, a supervisor's own spawn is not counted, and a parent
  whose depth could seat no supervisor is told nothing. A plan row's child is not counted: its
  brief carries its row's label.
- A child's ending carries a brief report (#2357), so the parent that wrote the brief sees what it
  cost: the bytes of brief sent and of tool results pulled, the brief's own cut rows, the
  repository files the child's `read`, `grep` and shell calls read, which of them the parent's own
  uncut reads already held by line range before the spawn in a file unchanged since, how many of
  the parent's children looked each one up (said from three), and what a reader said it lacked
  (`Missing:` as its last line, or a `missing` string in a JSON answer). It rides the finish
  notice, `result`'s `brief` and the trail's `ended` line as `report`; twelve files, then a cut
  row. A search over a file is listed and never called held, and there is no score.
- `isolation` is `none`, `worktree` or `container:<image>` (D286), from `rlm.run` or a plan
  delegation's `spec.isolation`. A container child claims the same lane, branch and merge as a
  worktree child; `docker run -d --rm` starts one container of the image over it at spawn, the
  lane bind-mounted at its own path with its git dirs and `.git` pointer read-only, run as the
  lane's owner, and the wall's `container` sends every bash call through `docker exec`; a killed
  call's processes in the container are killed before its job settles. It is removed when the child's record
  drops (reap, repossession, a failed spawn) and by name at the next spawn on that lane. A node
  whose card lacks `container` refuses before a lane is claimed; a missing image is pulled once
  with a notice. `Wall::under` hands a container and its image to every descendant: a `none`
  child shares it, a `worktree` child becomes a container child of the same image, and a kernel
  cell's `exec.spawn` (`bash()`) and a `spec` check run in it. The kernel, and the Python a cell
  runs itself, stay on the host under the session's sandbox.
- Admission refuses at lever `family.cap` (16, an eval run's levers raise it to 128) live sessions,
  at depth `rlm.maxDepth` (1, clamped 1..=3), at `family.max_children` (8, up to
  128) workers, and on a taken name (D346).
- `Standing { Worker, Reader, Service }`: reader and service stand outside the worker cap; lease,
  wall and family cap bind them all. A service (`rlm.service(name, brief, restart=3)`)
  respawns on its `ChildRecord` after `Failed { Provider | KernelDeath }`, ≤ 10 per 10 min.
- The wall only reduces and `under(parent)` makes it hereditary; it refuses at the tool adapter
  before permission, `deny_read` implies write-deny, and bash naming a denied path is refused.
  A walled session also walls the old spill root and every session store and spares its
  family's spill dir and its own transcript, at the read gate and in its contained profile.
- A lease is drawn under the roster lock; an ask past the parent's deadline less the 30 s
  cleanup reserve or its unreserved tokens is refused with both numbers, and an inherited
  window under 60 s is refused rather than given a zero lease. The child deadline is absolute
  from the grant, a short child budget keeps a protected final-answer reserve, expiry hard-stops
  a live child as `Failed { Deadline }`, and `rlm.extend` moves a live local child's deadline
  within the parent's remaining clock. `rlm.revoke` journals `custom{lease}` and sends `cancel`;
  at stop-grace expiry the child is `Repossessed` with its lane `Retained`. One still running as
  the process exits is `Interrupted`, so a plain follow-up runs it on after a restart.
- `ChildRecord::step` is the one writer of a record; `family::read_exit` the one reader of an
  exit. `retire` is the only exit from the roster: it refuses a worktree child with no
  disposition, aborts a live run, disposes the kernel, settles the lane, returns the lease and
  publishes one final `ChildUpdate`. A `worktree` lane goes back by `rlm.merge_worktree` (§14).
- A run ends as its own last reply left it: a reply carries its run's number, so a run that ends
  with none never reads as the run before it. A bad ending names one next call, from the class of
  its cause, as hint-graph edges out of `rlm.wait` on `child_ended(<fact>)`: the finish notice,
  `result`'s error and the member's `note` in `rlm.status` and `rlm.wait` end in the same line.
  Most name `rlm.send(name, …, followup=True)`, which starts the kept child's next run and lifts a
  cancel, with `deadline_s=` or `tokens=` where its limit is used up; a refused request and a
  child on another host name a new child. A child on another host takes no message after its brief.
- A parent's follow-up reaches a child that could not take a turn as it stands: its limits used
  up, its transcript no longer saving, its worktree given back, deleted, or cut off with the Yi
  that ran it. `SubagentHost::revive` builds the session again over the kept transcript, from the
  contract on its last `spawned` line: same id, role, tools, model and walls (under the parent's
  own of today), a new lease drawn from the parent's, billed from its next turn. A limit that ended
  it is renewed only when named (`tokens`, `deadline_s` on `rlm.send`, which need `followup`), its
  ledger line standing for a child off the roster; tokens it had left carry over. Its worktree is
  cut from the parent's HEAD under the same branch, with work HEAD lacks laid over it uncommitted
  and conflicts marked. A child that left `yi/<id>` has it moved to its commit before its checkout is
  retired; where that branch holds commits its head lacks, the checkout stays and the merge or
  follow-up is refused with the `git merge` that joins them, a plan's `done` before the parent's
  branch moves, and a discard never.
  `refs/yi/recut/<id>` marks a checkout still being made, whose files are
  never taken for the child's work, until the child has heard of its conflicts, and
  `refs/yi/before/<id>` keeps the work whole after one; a discard removes both. A child whose
  transcript lies outside this session's directory is the session's this one was forked from, and
  is refused. One rebuild runs at a time, and a service's respawn is the same rebuild.
  Refused by name: a line with no contract, a service, a child in a forked `tree`, on another host,
  or of a session that worked in another directory. Nothing runs again unasked after a restart.
- A child goes on by itself in one case: its connection dropped or timed out, or the provider's
  server failed, after a tool call made since the last time it did. It has what is left of its
  tokens and time, and one line is queued to its parent without waking it; a supervisor's own
  children run on through it. A quota, a key, a refused request and a stop are never carried on
  from.
- A child's replies are billed to its parent as each one ends, whatever ending follows; a dropped
  reply of unknown usage is billed by its settlement alone.
- `ChildUpdate` adds optional `session`, `role`, `task`, and terminal `elapsedMs`; the spawn trail
  adds `role` and `task`, and the end trail adds `elapsedMs`, `cost`, and `answerPreview`. Admission
  keeps the child session id, role, capped task and start instant; one terminal snapshot supplies
  both the update and trail. Fresh reap, repossession and parent close journal one end, never a
  duplicate after conclusion, and `parent closed` outranks generic interrupted or revoked text.
- State: `ChildExit { Completed, Failed { class }, Interrupted, Reaped, Repossessed }`,
  `FailClass { RefusedSpawn, Provider, KernelDeath, RedCheck, Deadline, LeaseSpent, OutputLimit,
  Unsaved }`, `ChildStatus`,
  `ChildActivity`, `ChildFlag { NeedsYou, Stuck }`; `family.rs` holds `Cause` and
  `MemberState { Queued, Running, Finished, Failed, NeedsYou, Stuck, RepossessionPending }`.
- Owner: [`runtime/src/subagent.rs`](../crates/runtime/src/subagent.rs),
  [`wall.rs`](../crates/runtime/src/wall.rs), [`lease.rs`](../crates/runtime/src/lease.rs),
  [`family.rs`](../crates/runtime/src/family.rs)
- Shapes: [`types/src/subagent.rs`](../crates/types/src/subagent.rs) (`ChildUpdate` on
  `_yi/subagent_update`), [`types/src/lease.rs`](../crates/types/src/lease.rs) (`Lease`,
  `LeaseRecord`, `ParentClose`), `ChildTrail` (the parent's `custom{child}` lines); child dirs
  `<parent file without .jsonl>/children/sub-<8 hex>` at the root, `<parent dir>/children/sub-<8 hex>`
  below it, `rlm-<pid>/sub-<8 hex>` for a root with no transcript (D317)
- Settled by: D165, D210, D215, D216, D218, D234, D307, D308, D309, D317

## 12. Mailbox
A family message: an envelope in the receiver's inbox before delivery, then its one queue.

- The host fills `id`, `from`, `to`, `seq`, `sentAt` under the `Desk` lock (`seq` per pair).
- The inbox is `custom{agent_message}` in the receiver's own store, appended before delivery (a
  refused write refuses the send), read as `history://<agent>/since/<seq>/custom/agent_message`.
- A body over 16 KiB is refused whole; a sender holds ≤ 16 open requests. `progress` and
  `failure` go up only; `cancel` comes down only.
- One queue `Queued { message, wakes, news }` per session takes mail, notices and steers,
  presented at every message boundary. `inform` wakes only with `followup`; `progress` never
  wakes and the queue keeps a sender's newest one; every other kind wakes.
- A run ending `Completed` with a request open is steered once; a second such ending replies
  with its last text, `answeredBy = "final_text"`. A child's `ask_user` is a request to its
  parent, answered by `rlm.send(child, text, reply_to=id)`.
- `rlm.wait` clamps to 1-300 s and returns `state` (`asks`, `settled`, `moved`, `timeout`),
  a cursor and `causes`; `rlm.receive` takes queued envelopes into `agent_message_read`.
- A target resolves by exact name, else the one child named `.../<target>`; ambiguity refuses.
- A letter to another session: a root sends to `history://<id or name>`, resolved as a read of
  it is and judged by the same wall; the target must be a root, a transcript directly under a
  repository directory of the sessions store. It is appended to `channel://mail-<id>`, receipt
  `stored`. `from` is the sender's `history://<id>`, its reply address; `origin` points at the
  sender's entry, `intent` at the words behind its run. A `ref` in the reader's own store
  (`family://`, `kernel://`) is refused.
- Each durable root subscribes to its own mail channel at bind, from the channel's start, with
  no heartbeat source, so `/heartbeat clear` leaves it: one todo per letter, any number open,
  `FollowUp`; an `inform` waits for the next turn. A sender in the same process makes it due at
  once; another process's waits up to a minute. The wake shows the envelope as fenced data.
  A subscription to another session's mailbox is refused, in any letter case. A mailbox holding
  256 unread letters refuses the next one by name, so mail for a session nobody runs is bounded.
- Only a root sends outside; a child is refused and asks its root. `request` refuses another
  session, whose reply comes back as a letter. The envelope must fit the 16 KiB channel cap.
- `hops`: walking back to what started the run, a mail wake gives its highest letter's hop and
  intent, the user's words or the task give 0, and family mail and notices are passed over, so a
  child's report keeps the chain. Another wake, a clock's, gives 0 only when the letter before it
  is over an hour old, so a clock between a letter and its reply cannot reset a live chain. A
  letter carries that plus one; past `mail.hopLimit` (20) the send is refused with `yi.HopLimit`.
- State: `Kind { Inform, Request, Reply, Progress, Failure, Cancel }`,
  `Delivery { Queued, Woken, Inboxed, Answered, Stored }`.
- Owner: [`runtime/src/mail.rs`](../crates/runtime/src/mail.rs),
  [`mailbox.rs`](../crates/runtime/src/mailbox.rs), [`post.rs`](../crates/runtime/src/post.rs),
  [`session/run.rs`](../crates/runtime/src/session/run.rs)
- Shapes: [`types/src/mail.rs`](../crates/types/src/mail.rs) (`Envelope`, `Receipt`)
- Settled by: D214, D230, D233, D235, D236

## 13. Plan and contract
A plan is a list of labeled todos with ordering edges, changed only by ops that `PlanEngine`
applies and journals. A todo's contract decides when it is done.

- The engine is the only writer. Every op, applied or refused, appends one digest-chained record
  (`sha256(prev ‖ canonical)`) to the root plan's journal, synced under the store lease, first.
- `plan.json` is the journal's checkpoint (32 KiB cap, schema-validated): a read regenerates it, a
  mutation refuses one that disagrees (`ExternalEdit`), one with no journal is `JournalMissing`.
- Todos are addressed by label; `after` edges order siblings, carry no data, are acyclic; ready is
  derived, never stored. A non-Active plan admits `view` alone (Done: also `retry`, `program`).
- `Actor::User` is minted only by `authority::confirmed`, from a permission prompt a tty process
  holds, for one request, valid while the plan revision it named still holds, with no time window.
  `yi plan` and the serve worker refuse user-only ops.
- Owner: [`crates/runtime/src/plan/ops.rs`](../crates/runtime/src/plan/ops.rs) (legality:
  `table.rs`).

State ([`doc.rs`](../crates/types/src/plan/doc.rs), [`op.rs`](../crates/types/src/plan/op.rs)):
- `TodoState { Pending, Running{by}, Blocked{on, note}, Done{output, resolution},
  Failed{cause, last}, Abandoned, Other }`, `BlockedOn { Child, User, External{probe}, Channel{address, filter?}, Other }`,
  `PlanState { Active, Done, Superseded{by}, Abandoned, Other }`.
- `OpKind`, 24 kinds; the `plan` tool schema shows three (`SHOWN_OPS`: `set, view,
  accepted_by_user`), a call's key may name the first 16 (`MODEL_OPS`): `set, init, append,
  drop, block, unblock, reorder, add_edge, start, done, fail, retry, decompose, supersede, view,
  accepted_by_user`, and every kind parses as `{"op": …}`. `split` adds one to four children
  (`<label>-split-<n>`, its parent in `extra.split_parent`, after the parent's prerequisites and before the
  parent) and moves no state; a parent splits once, a child never (its structural rung offers
  the targeted `append` alone), and the completion validator holds the parent, on `done`,
  `accepted_by_user`, `set` and `reconcile` alike, until each child is done or dropped.
- `Actor { Owner, Child, User, Host, Engine }`. User may apply every op; Owner every op but
  `fuse_reset`, `resolve`, `accepted_by_user` and a resolving `repair`; Host `unblock, reconcile`;
  Child `view, submit`; Engine `start, submit, done, fail, retry`.

| From | Op → To (`STEPS`); any other pair is refused |
|---|---|
| Pending | start → Running · block → Blocked · drop → Abandoned · add_edge → Pending |
| Running | done → Done · fail → Failed · block → Blocked · decompose → Running · accepted_by_user → Done |
| Blocked | unblock → Pending · drop → Abandoned · add_edge → Blocked · accepted_by_user → Done |
| Done | add_edge → Done |
| Failed | retry → Pending · add_edge → Failed · accepted_by_user → Done |

- Shapes: `.yi/plans/<root>/ops.jsonl` (gitignored) of `JournalRecord`
  ([`ledger.rs`](../crates/types/src/plan/ledger.rs)), `.yi/plans/<id>/{plan.json, artifacts/}`,
  `.yi/plans/.lock` (an OS file lock naming its holder's pid), `.yi/schemas/plan.schema.json`. Surfaces: the `plan` tool, host requests
  `plan.op`, RPC `plan`, `yi plan`. The session holds `Fact::Plan` as a pointer.
- Settled by: D192, D193, D223, D313.

### 13.1 Contracts
A `Contract` ([`contract.rs`](../crates/types/src/plan/contract.rs)) is 1..=16 items
`{id, critical, weight, decider}` with a `threshold` and a `min_coverage`. Its legacy `covers`
field still decodes so an old contract keeps its frozen digest.
- `Decider { Cmd, Schema, Example, Judge }`. `ContractClass { Writer, Reader, Inline, Service }`
  sets a floor (a critical `cmd`/`example`, `schema`, or either); `Service` is refused.
- `start` freezes the contract by digest with the attempt. `done` commits
  `verification_requested`, releases the lease, runs the verifier (own deadline, emptied env, a
  copy of the tree), re-acquires, compares the whole token, and commits the verdict with
  `Done{VerifiedDone}`, `done_refused`, or `verification_stale` for a moved token. The tree leaves
  out what Yi writes as it runs, the plan store and the session dir, wherever the project holds them.
- `Outcome { Pass, Fail, Abstain, Escalate }`. Staleness and abstention charge nothing. The
  refused verdicts on the attempt pick a rung of the red ladder (`plan/ladder.rs::LADDER`) under
  `plan.done_refusal_cap` (default 3): below cap − 1 a `done` runs its check; at cap − 1 it is
  refused before the check until a `split` of the todo or an `append` whose `for_task` names it;
  the cap-th derives `block{on: User}` with a stock three-option ask, and only an `unblock`
  carrying the user's reply to an ask readmits. A readmission buys one claim, spent by the next
  `verification_requested`; a `split` or targeted `append` that would buy none is refused. A
  `retry` opens a fresh count unless the attempt it ends reached the cap, whose count carries
  over. A split child without a contract completes on the caller's word, so a split buys its
  parent one cheap claim, once.
- The second attempt at a todo goes to the child that made the first (`SubagentHost::try_again`),
  with the brief and what it failed on. The third is a new child's, and so is any attempt after its
  spawn settings changed (role, model, effort, isolation, wall, a command check, a reader's context)
  or after the provider refused the request itself. A worker's changed context or stated criterion
  reaches the same child in its brief. A child that cannot be built again gives way to a new one,
  and the parent is told why.
- `start` refuses a `judge` item and names the deciders that run (`cmd`, `schema`, `example`);
  the variant decodes so old journals replay, and a started one abstains `no judge`.
- A legacy contract's retired `covers` globs are inert; its cmd items run at done.
- `Resolution { VerifiedDone, AcceptedByUser, LegacyUnverified }`. A todo with a contract or a
  stated acceptance completes only beside one, on every path (`set`, `import`, `repair`,
  `supersede` share the validator); any other on the caller's word.
- Owner: [`plan/done.rs`](../crates/runtime/src/plan/done.rs), [`plan/ladder.rs`](../crates/runtime/src/plan/ladder.rs). Settled by: D194, D216.

### 13.2 Worktree acceptance
A worktree todo needs a contract; it is Done only via acceptance or as `AcceptedByUser`.

- `Phase { Unsubmitted, Submitted, CandidateVerified, IntegrationPrepared, IntegrationVerified,
  IntegrationStale, Accepted, MergeFailed, Disposed }` is read from the attempt's records
  (`candidate_submitted` … `accepted`, `disposition`); `done` needs no missing record.
- `submit` commits the child's lane as the candidate; integration is prepared in a staging lane,
  never the user's checkout, and published under a generation check (re-prepared at most 2 times).
- Any other exit records `Disposition { Retained, Discarded, MergeFailed, RepossessionPending }`
  ([`acceptance.rs`](../crates/types/src/plan/acceptance.rs)); nothing merges to free a slot.
- Owner: [`plan/acceptance.rs`](../crates/runtime/src/plan/acceptance.rs). Settled by: D195.

### 13.3 Engine dispatch, finish, and the todo list
- After every op, `dispatch_ready` applies `start` as `Actor::Engine` to each ready delegated
  todo admission allows; the plan timer's `dispatch_ready_in` is the backstop.
- A plan child's end is the engine's: it stores the last answer and applies `submit`, `done`; a
  `fail` verdict fails the todo `retained`. The owner gets one `plan: accepted|refused|failed`
  line naming the product's address (`plan://` on accept, the `history://` child on a failure),
  never the product: `read`, `grep` and `rlm.fetch` open each address it prints.
- The `todo` tool keeps a session list of `custom{todo}` entries whose items are plan `Todo`s: a
  session todo is a todo with no edges, with an optional `t<n>` id and `done` evidence. With a plan
  open at depth 0 the list is the plan's view, each plan todo cloned in by `Mirror` after each op,
  less the delegation, contract and note its journal holds; `todo start|done` on a plan item is
  the owner's plan op, any other change to one is `TodoError::Mirrored`.
- A done todo's evidence is held against the ledger for display only: it is observed when a span
  it quotes in backticks appears verbatim in a recorded call's arguments or output, and claimed
  otherwise (`todo::claims`). Nothing is refused (D255); the HUD marks claimed rows. `TodoStore`
  keeps one history for those claims and the stop re-drives: an unchanged list reads only entries
  past the last consumed sequence, late evidence refreshes the claims, a list change rebuilds
  older observations without retaining transcript copies, and a typed prompt starts a fresh
  artifact-write set and source-text window.
- Owner: [`schedule.rs`](../crates/runtime/src/plan/schedule.rs). Settled by: D224, D225, D226,
  D229, D275, D282.

## 14. Lane
A lane is a git worktree slot, leased from a per-repository pool and handed back by move.

- A root session claims one unless `--here`, `lanes.enabled: false`, a cwd outside a repository,
  or `--headless` without `--lanes`. `--isolation worktree` (yi-sdk's `isolation="worktree"`)
  claims one whatever `lanes.enabled` says, refuses a cwd outside a repository, and with `--here`
  is refused at launch; `--isolation none` is `--here`. `--isolation container:<image>` is a
  worktree claim plus one container of the image over the lane, journaled in the launch record so
  a reopen keeps it and refuses another place; with `--here`, a deny word or `--scope` it is
  refused at launch. The container goes before the lane settles, and `<n>.container` beside the
  slot lets the next claim remove one a dead root left. A check over a folder that container does
  not mount runs in a one-shot `docker run --rm` of the image, removed after every run; one a
  killed `yi` leaves is swept by nothing and lives until its command ends.
  A scoped session starts no container child, since only a sandbox reads a scope, and a daemon
  session's `session/new` refuses a container word.
- The pool is `~/.yi/lanes/<hash>/<n>`, keyed by the common git dir; `pool.lock` serializes
  claims; a slot is live iff a process holds its `.held` flock.
- A claim resets the slot to `origin/main` (else `main`, `HEAD`, or a given commit), checks out
  `yi/<session>` and locks the worktree `session:<id>`; a `yi/<session>` holding commits the base
  lacks is checked out as it stands, never reset. With `lanes.slots` unset it never refuses.
- A resumed session takes its own slot before any free one, and one that left its slot clean gets
  that slot back while no other session has it; a dead holder's clean slot with its branch in `main`
  is free. A dirty tree is never free, with a session recorded or without one.
- Every hand-back takes `self`: `discard` cleans the tree and deletes the branch, `release` detaches
  and warms, `Drop` detaches; over a dirty tree `release` and `Drop` keep the session and branch, so
  the slot is that session's orphan. `discard` and `yi lanes reap` are the only tree wipes, and each
  counts the paths it dropped. A child's lane returns through `rlm.merge_worktree` (settle, stage, publish) or
  `rlm.discard_worktree`, never for a running or plan-dispatched child (§13.2). `merge_worktree`'s
  optional `check` meets the host gate a spawn's check meets, then runs in the lane with a cleared
  environment under the session deadline before the lane settles, so its unignored writes are
  committed with the child's work; red or cut, the reply is `merged: false` with
  `check: {exit, tail}` and the branch kept as a conflict keeps it, with no disposition recorded.
- `/land <title>` merges `origin/main` in, pushes, opens a pull request, and polls every 60 s for up
  to 2 h. The forge is `GitHub` (`gh`) for a `github.com` origin, else `Forgejo` (`fgj`).
- The warmer runs offline under Seatbelt, only for a lockfile hash a session already synced.
- `LaneHandle::row` alone builds the status-row text: the repo's name, no slot number.
- Owner: [`crates/runtime/src/lane/mod.rs`](../crates/runtime/src/lane/mod.rs).

State: `ClaimBase`, `TreeState`, `SlotView { Idle, Held, Orphan }`, `Forge`. Shapes:
[`lane.rs`](../crates/types/src/lane.rs): `SlotState` at `<pool>/<n>.json`, `Landing { Unlanded,
Pushed{branch}, Open{pr, jobs, behind}, Merged{pr} }` (as `_yi/landing`), `LanesConfig{enabled,
slots, land}`. CLI `yi lanes [reap <slot>]`; slash `/lanes`, `/land`, `/discard`.

- Settled by: D119, D120, D123, D124, D130, D203, D208.

## 15. Goal and schedule
### 15.1 Goal
One objective per session, stored as `Fact::Goal` outside the transcript.

- `goal.create {objective, token_budget?, check?, check_timeout_ms?}` fails while one is open;
  `goal.update` takes `blocked`, or `complete` once discoveries drain and `check` passes.
- The host writes `BudgetLimited` once tokens used reach `token_budget` (and steers
  `budget_limit.md`), and `Blocked` after an Error stop. Nothing writes `Paused`/`UsageLimited`.
- On `AgentEnd` with an Active goal it sends `continuation.md` as a follow-up, unless one is
  pending or an Aborted stop set the latch that user input clears. Compaction drops goal prompts.
- Owner: [`goal/mod.rs`](../crates/runtime/src/goal/mod.rs). State: `GoalStatus { Active, Paused,
  Blocked, UsageLimited, BudgetLimited, Complete, Other }`
  ([`goal.rs`](../crates/types/src/goal.rs)).
- Surfaces: host requests `goal.{get,create,update}`; RPC `goal`, ACP `_yi/goal`. Settled by: D52.

### 15.2 Schedule
A `JobStore` holds jobs and claims; an in-process `Scheduler` delivers due jobs to sessions. A job is
a subscription: to the clock `clock://<schedule>` (D283), or to a channel (D287). Its tick creates
a todo or unblocks one and wakes the session, and the woken agent decides what to run.

- A root session's `scheduled-jobs.json` is `<sessions>/schedules/<session id>/`, so its clocks
  survive a restart; a child's is its runtime directory's. Each is interned by path, one timer each.
- A claim is persisted before delivery and re-arms `next_run_at` from claim time; the ticks it
  stands for are counted, and `catchUp` (`once`, `skip`, `all`) decides their todos. Recovery marks
  open claims `INTERRUPTED_ERROR`. The timer re-reads the wall clock at least every 60 s. A failed
  ledger write is one notice to the ledger's sessions until a write succeeds or the error changes;
  a failed lane tells its own session.
- A tick appends one session todo: the label or instruction plus `@ <tick>`, the instruction as
  its note, the setup's `user://<n>` as intent, a `clock` stamp; `overlap` (`skip`, `buffer_one`,
  `allow`) bounds the open todos one job may hold. The wake names the address and the todo only.
- A todo blocked on `Channel{address: clock://…}` arms one job with `unblocks`; its tick unblocks
  the todo (a plan row through the engine as the host). The todo is the authority: a restart
  re-arms every wait from the rehydrated list.
- `/heartbeat halt` holds every job of every interned store (`halted`) and every bound session's
  turn and machine wakes; `/heartbeat resume` lifts it, and only it while it is in effect. Both are `custom{halt}` records.
  `spend.alertTokens` and `spend.alertUsd` each queue a shown `spend_alert` notice per multiple
  of tokens or billed dollars crossed, children counted by their `ChildUpdate`. `spend.dayAlertUsd`
  does the same for the local day's billed dollars across every session: the total is seeded at each alarm's first attach from
  the day's session files, grows with the live session's replies and children, and
  restarts from zero past local midnight; it counts replies only, so it runs late, never early.
- Claimed jobs group by `Job.session_id`, serial within and concurrent across groups. The
  deliverer feeds `should_defer` whether the session is streaming, compacting, or has queued
  steer/follow-up work behind a running turn, so a heartbeat due mid-turn or mid-compaction
  defers to the next boundary instead of interleaving with it; a deferred tick retries within 30 s.
- A channel is `<sessions>/channels/<name>.jsonl`, its `<name>.json` meta (source, required
  retention, acks) and a `<name>.lock`: the home assigns offsets, keeps an id once, syncs before an
  ack, refuses `data` over 16 KiB by name, and truncates past retention only behind the slowest ack.
  It is never authority once delivered: the target's log is written first, then the ack.
- A channel job carries `channel: {address, path, filter?, batch?}` and ticks on its cadence (60 s
  unasked); a landing message pokes it due, and a tick on a channel no adapter feeds with nothing
  past its ack re-arms in memory, with no claim and no ledger write. It filters on the host (`key=a|b`
  admits any listed value, which is how `actor=alice|bob` gates who can start work), creates one todo
  per batch (stamped `channel: {job, ids, thread?}`) or unblocks its waiter, and wakes with the
  messages fenced as data. A message whose `data.thread` has an open todo joins that todo's stamp as
  follow-up input; one on a new thread opens its own todo whatever the job's overlap.
  `External {probe}` is an `exec` wait on `ok=true`. [`plan/timer.rs`](../crates/runtime/src/plan/timer.rs)
  runs only leases, stuck children and the dispatch backstop.
- Adapters: `exec://` and `file://` in the host; any other scheme is `yi-adapter-<scheme>`
  (`~/.yi/adapters/`, then `PATH`) over JSON lines (`adapters/README.md`), one per channel per
  process, restarted within `rlm.service`'s intensity and past it stopped with its subscriptions
  paused and told; `/heartbeat halt` stops them all. An `exec://` command a tool call or the
  kernel arms is judged as the bash call it amounts to, and runs contained outside yolo; a source only waits
  read backs off to `plan.probe_max_s` while its level holds. A wake shows at most 32 KiB.
- Surfaces: RPC `heartbeat`, ACP `_yi/heartbeat` and slash `/heartbeat` (default `every 5m`, one
  per session, reaching the solo TUI, the console and ACP `_yi/slash`); kernel
  `rlm_heartbeat.{list, create, update, delete}`, `create` taking `overlap`, `catchUp`, `intent`,
  and an `address` with `filter`, `batch`, `windowMs`, `minIntervalMs`, `retention`, which
  `rlm.subscribe` sends.

Owner: [`schedule/mod.rs`](../crates/runtime/src/schedule/mod.rs). Shapes:
[`schedule.rs`](../crates/types/src/schedule.rs): `CronSchedule{kind: { Once, Cron, Interval }}`,
`Job`, `JobStatus { Active, Paused, Completed, Cancelled }`, `JobSource { Cron, Heartbeat,
RlmHeartbeat }`, `DeliveryMode { Steer, FollowUp }`, `Overlap`, `CatchUp`, `ClockStamp`,
`HaltRecord`; [`channel.rs`](../crates/types/src/channel.rs): `ChannelEntry`, `ChannelMeta`,
`Retention`, `ChannelSub`, `ChannelStamp`. Settled by: D86, D246, D283, D287.

## 16. Advice
A second opinion from a second model, asked for by the agent (`advise`) or by a person (`/advise
[question]`). Nothing asks on a schedule: no review is forced, and advice holds no call.

- The advisor is a reader child of the root, in the root's folder, on `models.advisor` and
  `advisor.thinking`; unset or unresolved, the session's own model answers and the answer says so.
- It is seeded with a packet: the person's words, the last `turns` turns of work, the diff and a code
  map, each part under its own cap with a `[…]` row at every cut and in place of a part that could not
  be read. It then has six replies, the answer among them, to look for itself with `read` and `grep`,
  inside the session's own walls.
- The ask owns its child's ending ([`subagent.rs`](../crates/runtime/src/subagent.rs) `claims`), so an
  answer arrives once, whole. A tool call waits 240 s; past that the work goes on and the answer comes
  as a message. A program that exits when its session goes idle (`yi ask`) waits it out instead. A
  typed ask waits until it ends. Stop ends any of them, with a turn running or not, and wakes nobody.
- A typed ask lands as `custom{advice}`: every surface draws it, and the model is told that the words
  are the advisor's and that it decides whether to act.
- Advice never grants permission. An `ADVISOR.md` at the session's folder, committed or granted by
  `yi trust`, adds what a project wants watched for; one that is neither is named in the answer.
- The root's prompt says when to ask ([`advise.md`](../crates/runtime/src/prompts/advise.md)); a child
  has no `advise` and is not told of it. Three replies point at it, each once
  ([`nudge.rs`](../crates/runtime/src/advise/nudge.rs)): a plan that opens with four steps, a first
  list of six, and a check red again after two edits.

Owner: [`advise.rs`](../crates/runtime/src/advise.rs). Amends D50, D56, D59, D80: `custom{advisory}`
still loads from an old session and is never written.

## 17. Surfaces
### 17.1 CLI
`yi` is the binary of `yi-cli`. Arguments are hand-parsed with `lexopt` against one table of verbs and flags ([`commands.rs`](../crates/cli/src/commands.rs)): dispatch routes by it, the parser refuses a flag it lacks, `yi --help`, `-h` and a bare `yi help` print it and exit 0, and the shipped completions are checked against it.

| Verb | What |
|---|---|
| `yi` / `yi <words>` | TTY: bare opens `console` (`tui` with `--solo`); words open `tui` with that prompt. No TTY: bare prints a verb banner; words run `ask`. A lone word one edit from a verb (four or five letters; two edits from six) is refused with the verb and `yi ask <word>`, and a verb that reads no words (`version`, `rpc`, `acp`, `doctor`, `gc`, `serve`, `console`; `undo` reads only `list`) refuses trailing ones; `console` and `serve` refuse `--thinking`, `--system`, `--schema` and `--deadline` (a headless console drive reads `--deadline`), which never reach their sessions |
| `ask`, `rpc`, `acp`, `serve` | One headless run (plain text puts a blank line between one turn's text and the next; `--json` prints each event as a JSON line, and `--no-deltas` leaves out the `message_update` ones); `--allow-write DIR` and `permissions.allowWrite` make a directory writable to contained commands and write tools, `--scope GLOB` (repeatable) confines the run's writes in the tree to what a glob names (§8), and each `permissions.allow` entry (`TOOL PATTERN`, a glob over the call), or `--allow` entry on `ask` and `acp`, lets a matching call run unasked; `--name TITLE` stores a new root under that title and `--tokens N` stops the root at the reply whose fresh tokens pass N, a child's lease rule (`ask` and `acp` only); a JSON-lines loop on stdio; one ACP worker on stdio; the ACP daemon (§17.2) |
| `console`, `tui` | The workspace shell (§17.4), starting a detached `serve` when none answers, or joining another host's with `--on <host> --cwd <path>` (§17.2); the solo chat (§17.3) |
| `attach` | This machine's `serve` over stdin and stdout, for `ssh <host> yi attach` (§17.2) |
| `sessions list\|show\|rm`, `stats [id]`, `undo` | The cwd's sessions; one session file replayed for per-tool latency, failures and tokens; restore the files the last turn changed. `stats --since <span> --by model\|upstream\|day [--top N]` folds every session, children and legacy `rlm-*/sub-*` files included, into requests, billed dollars, hit rate, reads per write, write share, reasoning share and prompt p50/p90; `stats --by prices` fits each (model, upstream) route's price per million tokens from the replies' billed totals (30 replies at least) and marks drift past 20% from the catalog; `stats --by plan` counts every applied plan-engine op by kind and actor class from the sessions' `plan_op` entries and the plans directory's `ops.jsonl` journals, with totals for delegations, acceptances, `done_refused` and retries; `stats --by failures` ranks Yi's own failures and the person's logins, limits and network by calls lost, a session counting for at most 25, the person's sessions apart from automated runs, each with its next step: a version that fixed it (`docs/known-fixes.json`, which the recorder writes from a change file's `fixes: <id>`), a sign-in, or `yi debug report <id>`, which prints one written up to send and sends nothing. A turn stamps its session with the build (`yi_build`), so a fix that did not hold reads `came back`. Once a day a session start counts the days since on a thread nothing waits for, and a failure one session hit 25 times is one line at the next session's start (`health.notice`) |
| `lanes [reap <slot>]`, `gc [--fix]`, `trust [list\|revoke]`, `gate <cmd>`, `fetch <url>` | Lane slots (§14); the retention sweep (§7.7); repository trust (§8); the permission decision for a command, exit 1 when refused (§8); one resolve through the wall (§10) |
| `plan lint\|report\|fuse reset\|repair\|accept\|resolve\|<op>`, `why <file>:<line>\|<plan>/<todo>`, `todo [list]` | Plan ops as the owner; blame to commit to todo to goal; the newest todo list (§13) |
| `memory list\|show\|search\|forget\|import\|import-claude\|stats\|check\|rebuild`, `catalog [refresh [provider] \| usage [provider\|all]]`, `models [recommend [--role R]\|refresh]`, `doctor [--fix]` | Memory stores (docs/memory.md); the model catalog (§5); model suggestions per role (§5); session invariants checked, safe ones repaired; subscription quota per provider (`yi_ai::quota`, also `/quota`) |
| `plugin list\|add <name>\|--all\|remove <name>\|sync` | Pinned external programs (`yi_tools::plugin::PLUGINS`: a version and one sha256 per target, and the member's own): `add` downloads, verifies and publishes one, with the skill directories its row names, into `~/.yi/plugins/<name>/<version>/` and deletes its older versions; `sync` brings each installed one to this binary's pin. A row is a `Program` (a tar.gz member, or with an empty member the download itself, published as its name) or a `Tree` (a zip unpacked whole by the in-tree reader, its member the executable inside, its digest checked before the one rename): `chrome`, Chrome for Testing's headless shell, is the one tree, and the `agent-browser` plugin's daemon is the other thing that starts it. Yi uses only the pinned version, else a program on PATH; spawns through `yi_tools::command` (the bash tool, the post-edit check) and the kernel, at boot, put the installed programs first on PATH, and a tree is neither on PATH nor carded: the console starts it, never the model. A `Host` is a program the model runs that drives this machine: `add --all` and the eval containers skip it, so `agent-desktop` arrives only by name. The sandbox refuses it, and `yi_permission`'s desktop table lets only its plain name out: one yes per app per session, read from `--app` or from the app a ref's snapshot record names; a terminal, an editor, settings or a password app, and any verb or flag the table does not name, ask every time and keep nothing; a browser is refused in every mode; what it prints returns in a `yi-external` fence `agent-browser` is the second `Host`: its daemon cannot run in the sandbox, which bans unix sockets, and a Chrome outside it would read every file while any contained program drives it over its loopback debug port, so `add` also installs `chrome` and writes a script that runs it inside a sandbox with its own sandbox off (the two cannot nest), reading what a contained command reads, writing only temp. Unlike the others it has no route through a program on PATH: the gate refuses the plain name in every mode until the pinned program, its config and that script all stand, so a copy on PATH or an interrupted `add` starts no Chrome outside the box. The default session's Chrome has loopback alone and needs no question; `--session web` adds the internet by address, and one yes covers it for the session. `yi_permission`'s browser table lets only the plain name out, asks every time for what the daemon itself would do, and refuses real logins and a visible window in every mode. |
| `tool import just [recipe ...]` | One exec tool per recipe of the project's justfile, under `~/.yi/tools`, its schema the recipe's parameters (§7.1) |
| `update` | the installed binary, and the release's skills written over `~/.yi/skills`, each top-level directory the release ships (`yi/`) replaced whole so a skill it dropped goes (other skills kept), from the latest signed release, only when this process is that install; a token in `~/.config/fgj` for this forge is sent with the request |
| `login`, `logout`, `setup`, `mcp …`, `version` | Provider credentials; the model, saved permission mode and optional classifier, offered once on the first terminal launch with no config (D300); the MCP client (§7.6), refused unless `mcp.enabled`; `yi <version>` |

- The default permission mode is `permissions.mode`, else `auto`; `--confirm` selects `ask`, `--yolo` selects `yolo` (§8).
- `yi ask -` reads the prompt from stdin: one argument past Linux's 128 KiB cap is refused before `yi` starts.
- Exit codes: 0 ok; 1 error; 2 usage, bad flag, bad config (a `permissions.allow` or `--allow` entry
  that is not `TOOL PATTERN`, a `--name` that is not a title, a `config.json` with no last good copy
  that loads) or refused build; 3 an answer failing
  `--schema`; 4 a root stopped at its `--tokens` limit (`final` kind `lease_spent`), or a headless `ask` whose last tool
  call was refused with no one to ask: stderr names it, `--json` ends with `{"type": "denied", "tool",
  "args", "reason"}`, and the tool result already carried the `permissions.allow` entry that would run
  that exact call (a `--scope` refusal carries none: no rule lifts it). Under `--json` an agent failure is in-band and exits 0. Errors print `error: …`.
- `~/.yi/config.json` is the only config file, parsed strictly before dispatch and read again as each
  session starts, since the console's settings page saves it while workers run; every struct is `deny_unknown_fields`
  and `migrate` drops keys an older build read, reporting each. Each start that loads it keeps its
  bytes, when they changed, as `~/.yi/config.last-good.json` (0600, renamed into place), so a file
  broken since the last start that loaded it (a hand edit, a typo) does not stop Yi: a start whose
  file fails, or holds a `permissions.allow` entry that is not `TOOL PATTERN`, runs on that copy,
  never rewrites the file, and names the error (values in it elided, field names kept),
  the file and the copy's time on stderr, as a `_yi/notice` opening each ACP session its worker opens
  or resumes while the file still fails, and as a notice opening a solo TUI session; `yi doctor`'s
  `last-good` row fails while it is in use or when this build cannot read it. A key a newer build
  wrote is not covered: that build's first start keeps the copy with the key in it. `yi --version`,
  a probe and not a start, neither keeps nor takes the copy, so `yi update`'s probe refuses a
  release that cannot read the file. Keys: `model`, `thinking`,
  `models{primary,summarizer,advisor,classifier,selector,webSearch}`, `webSearch{engine}`,
  `bash{autoBackgroundMs}`, `plans{dir}`, `plan{staleReminderTurns}`, `mcp{enabled,tokenStore}`,
  `kernel{prewarm}`, `console{autoSide}`,
  `edit{freeformGrammar}`, `keys{<action>:<key>}`, `tui{pace,follow}`, `lanes{enabled,slots,land}`,
  `catalog{enabled,refreshHours}`, `health{notice}`, `telemetry{enabled}`, `routing`, `rlm{maxDepth}`,
  `classifier{url,timeoutMs,approve,approval,allowAt,allowDestructiveAt,askAt,askTimeoutSecs}`, `permissions{mode,allowWrite,allow}`,
  `mail{hopLimit}`, `open[{name,command}]`, `providers{<id>:{baseUrl,api,apiKeyEnv,apiKey,models}}`.
- The default cargo feature `tui` gates `yi-tui` and `yi-console`; without it both verbs exit 2.
- Owner: [`main.rs`](../crates/cli/src/main.rs); config:
  [`config.rs`](../crates/types/src/config.rs)

### 17.2 ACP and daemon
`yi-acp` and `yi-console` speak ACP v2 over JSON-RPC 2.0 with the upstream
`agent-client-protocol-schema` crate (1.17.0, feature `unstable_protocol_v2`, module `v2`), the
types-only half of `agent-client-protocol`: the standard shapes are its structs, built and read
through its builders. `yi-types::acp` keeps Yi's own (`AcpMeta`, `AcpRoute*`, `AcpForkParams`,
`AcpCommitted`, `AcpPromptResult`, `AcpPending*`, `AcpShow*`, `DaemonLedger*`) and one standard
family, the permission request with its options and subject: the daemon's `_yi/pending` list is
built from it and the desktop client decodes it, and `yi-types` takes no protocol crate (§2). The
desktop client holds its own config-option and stop-reason shapes. The wire is measured against the crate's own
schema, upstream `schema/v2/schema.json` at tag v1.17.0, vendored under
`crates/cli/tests/fixtures/acp-v2/` beside the older `schema-v2.0.0-alpha.5` file (D351, whose
hand-rolled subset the crate supersedes): every frame a faux session emits must pass it, with no custom root field and no
`other` value outside `_`. Yi's own fields on a standard shape ride `_meta.yi`. `initialize` advertises `session: {delete: {}}`; below version 2 it fails −32602,
an unknown method −32601, bad JSON −32700. Both sides send `_meta.yi{version, revisions}` (`AcpHello`) at
`initialize`: the Yi version and the `_yi/*` revisions they speak (`REVISIONS`; none named is
revision 1). A daemon refuses a client sharing none −32602, and the console refuses such a daemon
and stops redialing, both with one sentence naming both versions and where to run `yi update`.

| Method | Side | What |
|---|---|---|
| `initialize`, `session/new`, `session/resume{replayFrom?}`, `session/list` | both | The daemon routes new/resume by cwd and lists from its ledger without a cwd |
| `session/prompt`, `session/cancel`, `session/close`, `session/delete`, `session/set_config_option` | worker | A prompt is answered `{messageId}` once it is inserted, the id its `user_message` carries; a busy session queues it as a follow-up (§4.3) under the same lock that decides whether to start, so queue order is send order, and answers at once with `{messageId, queuePlace}` (1 is next after the running turn), a close then drops it unrun without a second answer; a client-chosen `_meta.yi.requestId` (at most 256 bytes) makes a resend safe: a repeat is answered with the first answer and inserts nothing, from the worker's memory or, after a restart, from the `custom{prompt_request}` record written once that prompt's `user_message` is saved, and the console resends an unanswered prompt under its id on the next link; text and `resource_link` blocks reach the model; config writes carry `type: "id"`, config ids `mode`, `model`, `thought_level` |
| `_yi/kernel_execute`, `_yi/tracked`, `_yi/branch_diff`, `_yi/why`, `_yi/slash` | worker | Kernel code (§9), judged as the model's `ipython` call is, ask included; tracked paths (≤ 64); the lane's diff against its base; a hunk's blame chain, or for a line no commit holds the timeline's row that wrote it (`by`), or in `note` that it is not known and which limit the look back hit; a session slash verb |
| `_yi/read{address, offset?, limit?}` | worker | A far client's one read: an address served by the session's own resolver (§10) and judged by the same permission decision as the model's `read` call, except that it never asks: a verdict that would ask refuses, naming why, and a session with no broker refuses every read; its wall refuses by name, a folder whose refusal is only a key store below it says to list its subfolders one at a time, and a `local://` folder answers its listing; the text keeps the cut row the model reads and `next` is the `offset` that reads on; it writes no fetch-log row |
| `_yi/page_open{page, url \| html, width?, height?, scale?, phone?}`, `_yi/page_input{page, seen?, input?}`, `_yi/page_close{page}`; `_yi/page` | worker, daemon-stamped | A browser page on the host for a client that has none of its own to show it: a paired phone, or a Mac that reached the host over ssh. The daemon stamps each verb with its sender over whatever the frame said, a paired device by its name and any other client by its connection, and sends the page's `_yi/page` notifications to that owner's connections that watch the session; `yi acp` on stdio serves the client on its pipe. A paired device's page survives a reconnect: the daemon tells the workers when its last connection ends (its pages close after a minute unless it speaks) and when it was unpaired (at once); any other client's pages close when it disconnects, and a closed session closes its pages. `url` is http or https and is refused by name when the session's wall (`deny_url`) covers it, as is every address the page itself lands on, which closes it. Every request the page makes is judged the same way before it leaves: the engine pauses each (CDP `Fetch`) and the pipe's reader lets it go on or fails it, failing closed when it cannot judge, so a walled frame, picture, fetch or redirect is never asked for; a websocket, which the engine does not pause, is not checked; the client is told the count once a page view. `html` (1 MiB at most) is a body the host serves itself from a file that lives only while the page is open. A frame is one picture in base64 with a `seq`, a PNG, or a JPEG at quality 50 once a page's PNG passes 96,000 base64 bytes (that PNG is not sent, and the page stays JPEG until its next page view); the host sends the next only once `seen` names the one it sent, keeping the newest and counting the ones it replaced in `dropped`, so one frame at most is ever unacknowledged. `after` counts the inputs the engine had been sent before the frame was read from it. Input is a tap, a scroll, a named key, text, go, back, forward, reload, size or `ask`; neither is a keep-alive. `ask{id, args}` is Design's question: `args` is data for the one script the host runs in the page (the element at a point, one style changed, all put back) with the host's own caps, and the page's `answer{id, result \| error}` comes back in a notification; `field` answers whether a text field has the page's keyboard, which is when a phone raises its own. `width` and `height` are the page's own points and `scale` the pixels to each: a moving page is sent one pixel a point, and one at rest once more at `scale`. `phone` tells every site it is on an iPhone, with touch and a screen the page's size, so it serves its phone layout. Two pages a client and four a worker process, the place taken before the engine starts; one not heard from for ten minutes closes. |
| `_yi/secret` | worker | `{sessionId, name, value}` answered `{ok, text}`: keeps the value in the keychain of the machine Yi runs on, off the worker's loop; the value is in no reply, log or session file, and a refusal says why in `text`. A request a worker leaves open as it ends, by a crash, `reload project` or a failed handover, is answered by the server with the error `Yi stopped before it answered, so this may or may not have been done.` |
| `_yi/quota` | worker | `{sessionId, provider}` answered `{sections}`, one a provider: plan, groups of models, and each limit's share used and reset; a provider that cannot be read has `error` in their place. `provider` is empty for the session's own and `all` for every one with a login; off the worker's loop |
| `_yi/skills` | daemon | `{cwd}` answered `{skills}`, each the word after `$` and what it is for: the skills a session of that folder on the host may use, asked before a session exists too; a path that is not absolute is refused, and the folders are read off the routing loop |
| `_yi/slash` `update`, `update status`, `reload project`, `reload all` | daemon | Answered by the server before routing, as `{text}`: `update` runs `<own path> update` as a child in its own process group with `YI_SERVED_WORKER` set, one at a time (a second is refused by name), relays each line as a `_yi/notice` to the asking session, or to the asking client under an empty session id when it named none (400 characters a line, 200 lines a run, each cap a `[…]` row), kills the group past 600 s, answers a failure with its status and last lines, and when the file at its path changed upgrades as `{}` does; while it runs every other upgrade trigger is held; `status` names the server's build, file and held upgrade and the asking client's `clientInfo` build; `reload project` is `_yi/worker_replace {cwd}`; `reload all` hands over even onto an unchanged file, refused rather than held on a blocker; `--accept-kernel-loss` on any; any other word answers the usage line. A pane resumed after `reload project` or a server move is told so after its replay. Plain `reload` goes to the worker and runs in one step on its request loop: the worker's job and ask blockers and that session's, its kernel saved, loaded again from disk, then `_yi/worker_replaced` to its clients and `session … loaded again from disk` after the next resume's replay; a session with its own system text refuses |
| `_yi/heartbeat`, `_yi/goal`, `_yi/steer`, `_yi/rewind`, `_yi/todo`, `_yi/plan`, `_yi/child_answer`, `_yi/child_replay`, `_yi/child_abort` | worker | Solo verbs over the wire (§4, §11, §13, §15) |
| `_yi/fork{entryId, position}` | worker | A new session branched `before` an entry (answered with the prompt to ask again in `_meta.yi.prefill`) or `at` it, attached beside the source, which keeps its own branch; any other position is refused by name (`AcpForkParams`) |
| `_yi/shutdown`, `_yi/seen` | daemon | Stop; clear a session's unseen count |
| `_yi/worker_replace{cwd?, binary?, acceptKernelLoss?}` | daemon | With a `cwd`, one root's worker moves to `binary`, by default the server's own build, and its sessions load again (`acceptKernelLoss` passes to its prepare); with neither, the whole server hands its listening socket to `yi serve --adopt` started from the file now at its own path, which loads every root's sessions from disk and answers `{pid, version, binary, sessions, failed}` (`AcpServerReplaceResult`); a blocker in any root holds it before any kernel is flushed: the request is refused at once with `AcpUpgradeWaiting` as its error `data`, `initialize` carries the same under `_meta.yi.upgrade`, and it is tried again every 2 s, serving clients while it only asks, until every root is idle; `acceptKernelLoss` lifts only the blocker of a kernel variable its snapshot cannot hold, for that file; a successor with no ready line in 90 s is killed while this server keeps serving |
| `_yi/pin{sessionId, pinned, cwd?}` | daemon | Pin a session to the top of the console's sidebar or unpin it, answered `{pinnedMs}`; the ledger keeps the pin's time, which orders the pinned list, and `session/list` carries it as `_meta.yi.pinnedMs`; `cwd` makes the ledger row of a session only the worker listed |
| `_yi/settings`, `_yi/set_default{id, value, was?}` | daemon | Every `config.json` leaf as a row (`yi_types::settings::rows`) with the file's value; save one, `null` unsetting it, refused whole by the row's rule or the strict parse and answered with the rows. `was` is the value the edit was made from: a row that holds another is not written and the refusal says "changed elsewhere", compared under the lock the write takes |
| `_yi/open{name, text}` | daemon | Save `text` as markdown under `~/.yi/exports` and run the `open` app named `name` on it, its `{path}` argument the file; the console never spawns, and only an app named in config.json runs; saved files are kept 7 days |
| `session/request_permission` | worker → client | Options `allow_once`, `allow_always`, `reject_once`; an edit's diff is the `subject` tool call's content, `changes` as `add`/`modify` on absolute paths and `patch` as `git_patch`; a client that closes the pane holding an ask, or quits, answers `cancelled`, which the worker takes as a refusal |
| `_yi/draft{sessionId, path, do: open \| peek \| edit \| save \| keep \| drop}` | client → worker | A person's unsaved text of one file, held by the host in `~/.yi/drafts/<sha256 of the path>/draft.json` so any app carries on from it. `peek` answers as `open` does and leaves the file unwatched, for a file looked at in passing; neither waits for another app's change to end. `edit` replaces `cut` bytes at `at` with `put`, `over` naming the text it was made on and `hash` what the whole must then be, so one made on any other text is answered `stale`; `save{hash}` writes only while the file is still the one the draft began from, `keep{disk}` takes the person's text over the `disk` they were shown, and `drop{hash}` throws the draft away only while it still says what they saw. The answer is `DraftResult{path, hash, base, disk, dirty, stale}` with `text` and `was` when the client's differ, `theirs` when the file changed under the draft, and `readOnly` as the reason a file cannot be typed into. A path is under the session's folder, or by whole path under the project folder of a session in its own checkout; text is at most 2 MiB; a draft untouched for 30 days goes. An agent's edit of a file with a draft says so in a row of its result |
| `_yi/settle{sessionId, path, do: start \| pick}` | client → worker | Settles a file whose text moved apart, one piece at a time. `start` merges the draft and the file over what both began from and keeps the pieces with the draft, `again` dropping every answer; a file that moves once more is merged afresh and the answers that still fit are kept. `pick{id, side: yours \| theirs \| both \| own, text, saw?}` answers a piece; `own` without `text` leaves it open until words are typed there, and an empty `text` keeps neither side. The `id` names a clash by its three texts, its place among those with the same ones and how many there are, so an answer never lands on another. `saw` is the hash of the words the answer is given over: where others stand there now, typed in another app or put there by a replace, nothing is done and the result is `stale` with the pieces as they are. Without it, words typed into an answer are never replaced. The answer is `SettleResult{path, hash, pieces}`: `same` lines, lines only one side changed, already in, and clashes with `was`, `yours` and `theirs`; the merged text is the draft, so `_yi/draft` types into it and saves it, a save being refused while a clash is open. `unknown` says that what both began from is not known, so every difference is asked, and `whole` stands for a file one side of which is gone or no text, where one of the two is taken whole. Each side is at most 2 MiB |
| `_yi/bring{sessionId, do: look \| start \| finish \| stop \| abandon}` | client → worker | The trunk brought into the branch a session works on. `start` merges in git's object store (git 2.38), so the session's folder is not touched; under an older git every answer carries `refused` with what to do about it and `oldGit`, so an app says it before anybody presses; each clashing file is settled with `_yi/settle` and listed in `files{path, left}`. `finish` writes the merge commit and moves the folder there by one fast-forward, `abandon` puts every answer away and has nothing to restore. A file renamed on both sides, a file against a folder, or a clash git names no file for, such as a folder the trunk split in two, is `refused` before anything begins, and by `_yi/merge` too. `look` changes nothing. A git that writes a folder, here or for `_yi/merge{sessionId, dry, stop}` into the project folder, holds that folder's lock in `~/.yi/merges` for as long as it lives, whichever host began it, and the lock file says what for: a second one is refused, a press that meets anything else waits up to 3 s for it and is then told what holds the folder, `stop` ends it with everything it started, and what it left is named with a command that takes out only that. A running one keeps its worker from being replaced. A `finish` that lands is recorded in the session after its answer, and a timeline asked for meanwhile waits for that. `refused` is why nothing can be brought in, `project` that the session works in the project folder itself |
| `_yi/history{sessionId, path, do: list \| compare \| text}` | client → worker | One file's timeline, newest first, 50 rows a page (`after` the last row's id for the next): each agent step, turn, undo, save and commit that changed the file's content, over every chat of the project and its subagents, one in its own checkout marked `elsewhere`. A row names a chat and a step only where the record does: a step whose tool names other files gives its turn alone, and a change two chats may have made is "A turn in this folder". A row is `HistoryRow{id, kind, at, title, was, now, chat, turn, by, added, removed}`, where `was` and `now` are the two versions as addresses `_yi/read` answers. `compare{was, now}` is the patch between two versions and `text{version}` one version's text as an editor holds it; a client puts that text into the file's draft (`_yi/draft`), so no version ever writes a file; while the file has a clash to settle or a merge holds its draft, the client says to settle that first. Renames are git's own finding, never a guess of ours: a commit's (`diff-tree -M`, one row "renamed from …" even where no line changed), the working folder's against `HEAD`, and one between two snapshots. Of files with one text the one whose path ends most alike is followed, and where two do, or the file was copied, or its old name went on to another file, the look back stops: fewer rows, never another file's. What a row cannot show is a `[…]` note: a file that is new under its name with no rename known, content past 30 days, steps switched off in a slow project, chats, commits and renames past the read limits, a command that ran while another chat's turn was open, a file git ignores, a version over 2 MiB. |
| `_yi/ping` | parent → far worker | A notification every 15 s from the session that placed a child on another host with `host=`. A worker that was pinged once and then hears nothing for 900 s ends as if its input had closed; one never pinged waits as before |
| `_yi/lsp{sessionId, operation, path?, line?, col?, endLine?, endCol?, newName?, query?, over?, id?, ticket?, oldName?}`, `_yi/lsp_cancel{sessionId, ticket?}` | client → worker | One question to the language server of a file, for a person's screen: `diagnostics`, `completion`, `resolve`, `signature`, `hints`, `hover`, `definition`, `references`, `rename`, `codeActions`, `format`, `outline`, `symbols`, and `servers`, `restart` about the folder. It is answered off the worker's loop, so a slow server holds up nothing else, and a cancel by `ticket` overtakes the question it ends without ending the server. Lines and columns count from 1, columns in characters. `over` is the hash of the text on the asker's screen: a file with a draft (`_yi/draft`) is read from the draft, waited for 400 ms, and an answer about any other text is `stale`. `oldName` is the word a `rename` is for: with another word at that place it is refused as `unanswered`. The answer is `AcpLspResult{state, note?, items, total?, hash?, server?}`, `state` one of `ready`, `starting`, `stale`, `cancelled`, `missing` (the note names the command that installs the server; nothing installs itself), `full`, `off`, `failed` (a server that has not finished its first exchange after 30 s is ended and fails with its last words; one still reading a project is not) and `unanswered`, which is about this one question; `items` holds at most 1000 (100 completions) with `total` when there were more, a change to files other than the one asked about carries them as `files`, in the shape of a `_yi/search` answer, for the person to look through and send as `_yi/edits`; a place outside the folder is marked `outside`, and one the session may not read is left out and counted; a session with files it may not read is answered by a sandboxed server of its own that cannot read them either. A quick fix that makes a file, reaches outside the folder or runs a command is left out and counted. One server for each language and folder serves every app and the model's `lsp` tool, stops after ten minutes unused, and at most `lsp.maxServers` (8) run. `lsp.enabled` gives the model the tool and is off; `lsp.apps` gives people the help and is on. A server starts as an editor starts it, in every permission mode: with the person's environment less Yi's provider keys, the network open, and whatever build scripts, macros or programs the project's own files name run as the person. A session with files it may not read is the one exception: its server runs in Yi's sandbox, which closes those files to it, and it gets none where the machine has no sandbox. A server and what it started end with the worker, however the worker ended. `_yi/lsp_permit` is the worker's own ask for one of the places the daemon counts |
| `_yi/search{sessionId, app, query, include?, exclude?, case?, word?, regex?, replace?, after?}` | client → worker | Every line of the session's folder holding `query`, walked in the order the `grep` tool walks it and with its ignore rules; a file with unsaved words is searched as they stand and marked `unsaved`. The answer is `SearchResult{files, next?, ms, stopped, cut}`, a file `{path, hash, unsaved, hits}` and a hit `{line, at, text, ranges}`; offsets are bytes of the text `hash` names, which is what an editor shows, and with `replace` each range carries what it would become (`$1` a capture of a `regex`). A page ends after 500 matches, or once it has read for 150 ms and for as long as its walk took, and `next` is the `after` of the one following; one search lists 5,000 matches, 5 MiB of matches and what they become, and a line's first 400 characters, each cut said in `cut` as a `[…]` row, as are the files left out for being over 2 MiB or not text and the lines over 10,000 bytes, which a `regex` is not matched on. A `replace` over 1,000 bytes is refused. A search with an `app` stops the one that app asked before it, which answers `stopped` |
| `_yi/edits{sessionId, files, do: preview \| apply, keep?, what?}` | client → worker | A proposed change to one or more files: a search's replacements, or with `what` a `rename`, `fix` or `format` of the language server or the `undo` of one, which names its row in the timeline and is made in every file or in none, a file with a clash still to settle included; each file is `{path, hash, edits}` and each edit `{id, at, cut, put}` in bytes of the text `hash` names. `preview` answers a diff a file. `apply` makes the edits whose ids `keep` holds, after every file still hashes to what it was proposed on: one that moved, or cannot be written, stops the whole and nothing is written. One set holds 5,000 files, each named once. A file with an open draft is changed in the draft and not on disk, any other through the guarded write the edit tool uses. An edit in a clash still to settle is left out and named in the reason of its file, since only the person answers one. It holds the folder's lock as a merge does, under a word of its own (a replace, a rename, a fix, a format, or a change for an undo), waits up to 3 s for whatever has it, and is then refused with the name of that. Each file written is one of the person's saves in its timeline: the answer goes first, the saves are recorded once the lock is let go, and a timeline asked for meanwhile waits for them. `EditsResult{files, undo}` says of each file `ready`, `made`, `moved`, `refused`, `failed` or `untouched` with the reason, and `undo` is another proposal held to the same checks. An app with a changed file open hears of it through `_yi/draft_changed`, as of any change to that file. A worker making one is not replaced until it is done |
| `_yi/tests{sessionId, do: open \| list \| run \| debug \| stop}` | client → worker | The tests of the session's folder. `open` reads the files for tests and starts nothing; `list` asks each runner for its own names, which builds the project; `run` takes `what: all \| failed \| file{path} \| one{path, name}`; `debug{path, name}` starts the session's debugger (`_yi/debug`) on that one test alone, held at its first line, a Rust test built first, and is answered when the debugger has it or with why it does not (Go is refused); `stop{run}` kills what that run started, however much it prints, but for a program that left its group and whose parent was over before the stop looked. Nothing of the project's runs before `list`, `run` or `debug`, one run goes at a time in a session, no timer ends it, and it ends with its chat, with the host, and with a host that was killed: the daemon ends what that one left and sends its apps `_yi/worker_replaced`, but for one that dies again and again as it loads. Runners are chosen by the files there: `cargo nextest`, or `cargo test` where it is not installed, for `Cargo.toml`; `pytest` for Python, read from its JUnit report; the project's own `vitest` or `jest` for `package.json`, read from its JSON report; `go test -json` for `go.mod`. Each package runs in its own folder, and one that is not installed is a `runners` row with `missing`, the command that installs it. The answer is `AcpTestsChanged{rev, full, runners, files, run, cut}`: an `open` answer is `full`, and any other holds what moved. A test is `{name, line, of, state, run, ms, message, output, at, old, missed}`, `state` one of `idle`, `queued`, `running`, `passed`, `failed`, `skipped`; a finished one never goes back, a later run gives a new one, `old` says that a result is no fresh one, for its file was edited since or, with `missed` too, a run since was to cover it and has no result of it: such a one counts in no run. Only the tests of a run take its results, the worst of two with one name stays, a test stands as the worst of its cases, and a runner that is cut short with tests unanswered is a row of `run.problems` with its exit code. One that came to its own end left them out by its settings (a marker, a `cfg`, a build tag): `run.leftOut` counts them. A test with no result keeps the one it had, `missed`, and where it was asked for by name a row says so. One that neither the text nor a whole run of its file names goes from the list, and pytest, which runs nothing once it does not find one test, is asked again for the others. A doc test runs with all of its package's, which no command can name alone. A compile error or a file that does not load is a row of `run.problems` with its place, `run.unsaved` names files with a draft (the saved file is what ran), and what no result came of is `run.log` as printed. Limits, each said in a `[…]` row: 20,000 tests listed (`TESTS_LISTED`), 200 failures with their output (`TEST_DETAILS`), 200 problems (`TEST_PROBLEMS`), 600 characters of a message, 4,000 bytes of one test's output, 8,000 of the run's, 16 MiB of one printed line (`LINE`), 256 MiB printed by a run (`PRINTED`), which is stopped there, and 4 GiB in one file of pytest's (`FILE`), which keeps there what a test prints. Names a pytest project has rules of its own for are said not to be read. Past 400 names (`NAMED`) a run of what failed runs their files whole |
| `_yi/debug{sessionId, do: look \| launch \| attach \| continue \| pause \| over \| into \| out \| restart \| stop \| thread \| frame \| frames \| break \| unbreak \| watch \| unwatch \| eval \| expand \| fold}` | client → worker | A person's debugger, one a session, run by the worker (`yi_runtime::debug`) and shown alike by every app: the answer is the whole state (`DebugState`), as `_yi/debug_changed` sends it, and the client that asked hears the notices from then on. `launch{program, args, cwd, env}` chooses the adapter by the file: `lldb-dap`, else `gdb`, for a built program or for the one `cargo` or the compiler makes of a Rust, C or C++ source, whose errors are output lines; `debugpy` of the project's own Python for `.py`; `js-debug` for JavaScript and TypeScript, whose requests to start another session are carried out. A missing adapter is answered with the command that installs it, and nothing installs itself. Breakpoints are the project's, with a condition, a log text and an off switch, kept in `~/.yi/breakpoints/<sha256 of the folder>.json`; its line is found again by its text, in the draft or the file each checkout has, however it was edited, and it is sent on the line the launched text had it. A file written since the program was built, or since a run or an attached program began, names no line: its breakpoints are not sent, and they and its frames say why (`unbound`). Frames and a variable's children come 100 at a time and output is the last 500 lines, each cut naming the ask that brings more. An end asks the adapter first, then ends the program it named, in whatever process group, if the adapter started it; one it did not is left running and said so, and one attached to is let go. Adapter and program end with the session or the worker, and no timer ends a run. A debugged program has the person's own rights, outside the session's sandbox, as the terminal pane's shell does, and any paired app may start, evaluate and attach. The model reads at `debug://` what a person's app already fetched, as it is, and has no way to move the program or to fetch more |
| `_yi/changes{seen?}`, `_yi/commit{message, pieces, branch?}`, `_yi/commit_message{pieces}`, `_yi/push{confirm?, branch?}`, `_yi/commit_stop` | client → worker | A person's commit of chosen pieces (`yi_runtime::commit`). `changes` reads the session's folder against its last commit, staged or not, as files with their hunks, each hunk's `id` moving when its text does; a new, binary, renamed or mode-changed file, one past 1 MiB, one past the answer's 4 MiB of patches, or one git cannot read is one whole piece, a submodule is `fixed`, a name with a repository under it in the last commit is never handed to `git add`, which would run that repository's filters, 500 files are listed and a `[…]` row counts the rest, `editing` marks a file the running turn wrote last, `unsaved` one with a draft, and `seen` naming the last answer's `id` is answered `same` without patches. One look at a folder runs at a time, and `note` tells a chat in a subfolder that the whole repository is listed. `branch` is the one the asker was shown, and a folder on another refuses. A commit takes `pieces` of `{path, id, hunks}`, no `hunks` meaning the whole file, into an index of its own made from `HEAD`, so the repository's hooks and its signing run and see only what was ticked; a piece that moved refuses it, a merge or rebase under way or an unmerged entry refuses it, a `HEAD` another commit or a switch of branch moved while a hook ran refuses it, and afterwards only the committed paths are reset in the real index, the rest of what was staged staying staged; `note` names a ticked file whose other staged text, neither on disk nor in the commit, the commit took the place of. git's lock is taken before the branch moves, as a link to a file in Yi's own `yi-commit-…` folder, so a host killed at any point leaves a lock that is provably Yi's, and the next look finishes or drops what it left, also where a person removed that lock by hand. A setting of the repository a hook changed is put back and named, what it had become kept beside it as `….yi-changed-N`, one copy of the same, and `changes` names the copies in its `note` for as long as they are there. A hook runs until it ends or `commit_stop` stops it, which interrupts it and gives it up to 15 s to put back what it keeps aside; unticked work that the hooks of a commit not made took away is named with the command that restores those files and no other; what it prints is told as `_yi/commit_changed{doing, running, output}` to every session of the folder, the last 30,000 bytes of it with a `[…]` row over the cut, and one commit, push, put back, replace or merge runs in a folder at a time, whichever app or host began it: they take one lock on it, whose file names what holds it, wait up to 3 s for it, and then say in words what they met; a commit or push that waits is told as running, its output naming what it waits for, `commit_stop` ends the wait, and what was ticked is judged after it; a process a hook left behind is neither waited for nor ended. `push` sends the branch to the one of its own name on the remote git is set to push it to, never forced; a branch that follows one of another name goes under its own, and `place` names the branch it makes. Where the remote is an address or not known, `changes` has no `push`, its `note` says so and for an address gives the git command that does it, with no key or query, and a push is refused in the same words; where a setting could not be read, neither is answered. `confirm` is what an older host asks for before its main branch. `_yi/revert_hunk{path, id}` puts one listed piece back as the last commit has it, a staged removal or rename undone with it, which the file's timeline lists as the person's save. What the file held is stored first, from the repository's top, and where that fails nothing is put back; a record that cannot be written is answered with the address of the stored text. Text staged under the file's own name stays staged, and a new name with other text staged than on disk is refused. The older form with `hunk` stores it first too. `commit_message` has the summary model draft a message, within 60 s and 24,000 characters of patch, and commits nothing: files that keep credentials are named and left out, keys in the rest are redacted, and `commit_stop` ends it with what it cost booked |
| `_yi/show{sessionId, address, cwd, strength}` | worker → client | Sent only to a session opened with `_meta.yi.shows`; `address` is a path, `path:LINE` or a `yi://` address as the model wrote it and `cwd` what a relative path is under. The client answers `{outcome, note?}`, `outcome` one of `peek`, `tab`, `front`, `refused`: the console opens the file in its editor panel, in front with the keys only for `front` after ten seconds with no key or mouse, else as a tab that waits. The daemon never parks one, answers it at once when no client is attached, and drops a client's error so another client's answer can win; the worker waits five seconds |

`session/update` carries the standard kinds (`agent_message_chunk`, `agent_thought_chunk`,
`tool_call_update`, `state_update`, `usage_update`, `terminal_update`), passes unknown kinds through
as `OtherSessionUpdate`, and adds: `_yi/event` (every `AgentEvent` verbatim, per-session `seq`),
`_yi/event_gap` (a broadcast lag), `_yi/replay` (a branch verbatim, at most 512 entries and 8 MiB per frame; a root's
last frame carries the ledger's `stats`, which the client sets its spend and cache rate from),
`_yi/committed{entry, ancestors, ancestors_notice}` (`AcpCommitted`: each user or assistant message as saved, with
the newest ordered active-main ancestry suffix since the prior commit cursor, bounded by the replay limits;
a cut names kept/total and `session/resume` with `replayFrom: 0` as the full-branch call), `_yi/config`,
`_yi/goal`, `_yi/todo`, `_yi/claims`, `_yi/plan_progress`, `_yi/name`, `_yi/workdir{cwd,lane}` (as it changes, and to
each client that resumes the session), `_yi/draft_changed{path,hash,disk,dirty}`,
`_yi/tests_changed{rev,files,run}` (what moved in the tests, `rev` one more than the last; a client that missed one asks `open` again),
`_yi/debug_changed{state, lines}`, `_yi/lsp_changed{path?}` (a server has something new to say: ask again),
`_yi/commit_changed{doing,running,output}`, `_yi/landing`,
`_yi/subagent_update`, `_yi/heartbeat_changed`, `_yi/compaction` (replay only), `_yi/<custom_type>`.

`yi serve` is a supervisor on `~/.yi/daemon.sock` (mode 0600): one `yi acp --cwd <root>` worker
per root, ACP v2 on both hops, request ids rewritten to `sup_N`; a second instance exits 0. The
ledger `~/.yi/daemon.ledger.json` is rewritten whole by rename and reloads with every state idle.

- The daemon owns no session; workers do, and a worker's exit fails its pending requests.
- One daemon serves a socket, the one that holds the lock beside it (`daemon.lock`). One that ends
  takes its path away first and then saves, and the one a client starts meanwhile waits for the lock.
- A worker nobody used for 10 minutes is asked what it owes (`_yi/prepare_exit`) and ends when that
  is nothing; its sessions stay listed, not loaded, with their terminals, and the next request
  starts another. A daemon with no worker, no client, no running program in a terminal and no unread
  request ends 10 minutes later, unless a service runs it, a person started it in a terminal, a
  device is paired with it or it waits at a relay. `yi ps` names what keeps it up.
- What is owed is one table (`owes.rs`: a row a reason, a column each for unloading a session, an
  automatic upgrade, a worker's end and the daemon's). A job or watcher set for later, a box and anything
  that cannot be told count as owed; an idle terminal and a program left by `nohup` do not.
- Under launchd or systemd the process the manager started stays after it handed over or found a
  daemon there: it serves nobody, passes a stop on, and exits 1 when no daemon has answered for 30 s,
  0 when a person stopped it.
- Mailing a request to a stopped session starts a daemon when none answers, unless a person stopped it.
- A row's activity is its last state transition, never a chunk; `unseen` counts only while detached.
- A worker request to a detached session parks, at most 8; past that the worker gets an error.
- Output fans out to every attached client and the first answer wins; a client at 4096 queued
  frames is dropped.
- A server started from the installed binary hands over at a client's `initialize` once the file
  at its path is no longer the one it started from; the record of retired roots is
  `daemon.handover.json` (`DaemonHandover`), and a file a handover failed onto is not tried again
  on connect, nor by an `initialize` carrying `_meta.yi.probe` (`yi doctor`'s read-only check). A
  development build hands over only when asked, and `yi update` asks. A move nobody asked for waits
  while a terminal the daemon holds runs a program (`_yi/pty_open`); one a person asked for goes
  ahead and ends it. Workers start
  from a hard link to the server's own file beside the socket, so a failed handover restarts them on
  the build that was working. Where no link can be made (the socket on another filesystem) workers
  start from the path instead, and the handover is refused by name, remembered as a failed probe is.
- `yi attach` copies its stdin and stdout to the socket, starting the server if none answers, so
  `ssh <host> yi attach` is a link to that host's server, which sees one more client. The console's
  `--on <host> --cwd <path there>` runs that ssh (`BatchMode=yes`, keepalives every 15 s, three
  missed, one OpenSSH connection kept per host for ten minutes) for each connect; a dropped link
  redials and resumes, and the status line names ssh's exit and its last stderr line.
- Owner: [`lib.rs`](../crates/acp/src/lib.rs), [`daemon.rs`](../crates/acp/src/daemon.rs)
- State: `Input{Client, ClientLine, ClientClosed, WorkerLine, WorkerReply, WorkerClosed, Upgrade, Shutdown}`,
  `SessionEntry{root, attached, unseen, last_state, last_event_ms, name, provisional}` (daemon.rs)
- Shapes: [`crates/types/src/acp.rs`](../crates/types/src/acp.rs) (`DaemonLedger`, `DaemonHandover`)
- Settled by: D1, D4, D40, D95, D113, D118, D328

### 17.3 TUI
`yi-tui` is the solo chat: an inline viewport on the normal screen above native scrollback.

- The UI thread is synchronous; the runtime runs on its own thread; intents return as `Command`s.
- Finished cells commit above the viewport once, in one synchronized update per frame: rows the
  viewport's top already shows are adopted where they stand, the rest arrive through scroll
  regions of two rows or more, a full-screen scroll and a repaint where none fits. Streaming text
  commits by byte cursor over stable slices; a thought commits before its prose; a reveal cursor
  paces the painted tail.
- `tui.follow` selects terminal-text following: `slide` keeps the existing one-row-per-frame
  movement and proportional catch-up; `page` jumps half the pane height (at least one row) when
  the live tail would cross the bottom; `still` never follows autonomously and shows
  `↓ N more rows · PgDn` above the composer. PageDown moves explicitly, and submitting a prompt
  returns to bottom. A held view keeps its anchor in every mode. Explicit config wins over the
  macOS Reduce Motion probe, which is read once at startup and selects `still`; unset otherwise
  defaults to `page`. The reveal and `tui.pace` are unchanged.
- Resize and mode change rebuild scrollback from the transcript; text wraps at width less 2; a
  frame draws only on change.
- A child's table sits in the live layer; no child card commits to scrollback. A finished row
  keeps a deadline from `tui.subagentLingerS` (default 20 s), the header counts down
  `leaves in Ns` and carries a top-right `✕` that dismisses finished rows early. Focus, hover
  and the `/agents` popup hold expiry and restart a fresh window; running children never
  expire. The durable record is the child transcript and the parent's tool result.
- One row budget, read off the screen's height, sizes reasoning and results. A live thought
  streams its newest rows in a window of rows/4 (4..=12, never shrinking while live) under
  `thinking · <elapsed> · <chars>`, which adds `last N rows · ctrl+o` once the window cuts;
  settled, it commits one `thought · <elapsed> · <chars> · ctrl+o` row, never a model summary.
  Verbose (ctrl+o) keeps thoughts whole; in the console a press on a folded thought or a tool card
  opens that one cell whole where it stands, and the next press folds it.
- A tool call is a card: an outcome-coloured `│` rail, per-tool hue, right-aligned chips, rows/6
  result rows (4..=12, doubled for a failed call; the whole result when it is at most one row
  more) then `… N more lines` when collapsed, a failed cut keeping its tail after that count. Running tool cards reserve that bounded preview
  region and its elision row, so a collapsed result fills in place; child cards use a bounded
  four-row answer window, and verbose rows still use the existing row pacing.
- Bottom stack: live tail, working line or orb, HUD (goal, plan progress, numbered todo block
  `Todos done/total`; `ctrl+t` hides it), composer or bottom view, status row (model, effort,
  lane row, landing, cost, `used / window`, session name).
- The composer stays up while assistance is open. A curly underline in the error color (macOS
  spelling), a ghost suffix, and a completion list for `/` verbs, `$` skills, `@` files, fetch
  schemes and emoji draw over the draft; a list opens only on typing. Esc closes the list and
  leaves the draft. Word completion defaults to auto. Autocorrect defaults off.
- The working line names an open wait (`AgentEvent::Wait`: a provider retry, a compaction, a
  kernel boot) with its cause and a countdown, and a tool call draws while its arguments stream.
- The palette is built in, tier from `COLORTERM`/`TERM` and light or dark from `COLORFGBG`
  (default dark), and a theme may be laid over it: `theme.dark` / `theme.light` name a shipped
  theme or `~/.yi/themes/<name>.json` in oh-my-pi's shape, whose `colors` keys replace the roles
  Yi paints (text, markdown, syntax, diff, status); chrome keeps its session hue (D436), a
  16-color terminal keeps its colors, and a 256-color one gets the nearest cube colors. The
  console's settings pane and solo `/theme` preview a theme live and save it. A tool card has two switches, the call on and the result off unless set: `theme.callColor` colours the code a call ran, a shell command or a notebook cell, and `theme.resultColor` colours its result, code by language, a verdict word at the start of an output row and a path's hue; a shell result takes its language from the files its command printed and each search hit from its own file. Off, that side is one tone on the plain ground with no colour of its own or the program's. `theme.toolColor`, the older switch, colours both sides when on and the result alone when off, so an old false never greys a call. A call about a background job (the command that became one, a wait on it, a stop, a result that arrived on its own) is a wait card in place of a tool card: a titled rule in the one colour of how the job stands, the command in the text colour, a bar with a bead where the job changed and a thin closing rule, read from the records the bash tool already writes by one vocabulary in yi-types that the desktop app shares. A job records when its command began, its limit and when it became a job; every result about it, and the result that reaches the session on its own, says how long it ran against that limit, so the card measures the job and not the call that waited. A durable watcher keeps each time its probe's output changed (the latest 32), and its wake is shown as a card of those changes and of how the watch ended; before, the wake was a message only the model read. Code is coloured by kind, and the built-in dark truecolor colours are measured to sit apart from each other and from the text; a shell line bolds its commands and gives flags, strings, variables and operators a colour each. The orb is [`yi-orb`](../crates/orb/src/lib.rs) over kitty graphics: the `Yi` mark at rest and one
  exact loop per agent state, left only at its exit points by a least-travel morph.
- The solo TUI's OSC 2 title is `Yi > <prompt>` while ready, `Yi ! <prompt>` while an approval
  or question waits, and `Yi` plus `○ ◎ ◉ ◎` every 250 ms while the foreground run is live, which
  includes retries, compaction and waiting on children (`Delegating`). The label is the first 40
  characters of the latest typed prompt; the solo TUI has no summarizer, so it shows no title.
  Background jobs and child sessions that outlive the run do not keep the title pulsing.
- `yi tui --headless --keys <script> --frames <dir> [--record] [--snap]` drives the real loop on
  an in-memory screen (steps `key`, `type`, `type-ms`, `wait`, `wait-idle`, `wait-frame`, `quit`);
  it implies `--here` unless `--lanes`, and the drive flags are refused without `--headless`.
- State: `Cell { User, Assistant, Thought, Tool, Explored, Task, Advisory, Notice, Footer, Rule,
  Divider }`. An advisory or a notice draws by its kind, read from its source word, its error
  class or its advisory severity and never from its prose: failed `✕`, refused `⊘`, warning `▲`
  and needs-you `?` sit on a rail in the kind's colour with the message in the text colour; a
  note `·` and host words to the model `»` are quiet and carry no rail.
- Owner: [`app.rs`](../crates/tui/src/app.rs), [`drive.rs`](../crates/tui/src/drive.rs)
- Settled by: D45, D47, D48, D73, D107, D126, D131, D136, D198, D199, D202, D204, D208, D256, D261

### 17.4 Console
`yi-console` is the workspace shell: an ACP client of the daemon (§17.2) on the alternate screen
with mouse capture. Its manifest names `yi-types`, `yi-tui` and `yi-browser`, and through
`yi-tui` its build links `yi-runtime` (§2).

- The protocol reducer runs synchronously in the UI loop; IO threads only move frames.
- A session pane runs `yi-tui`'s chat reducer, fed from `_yi/event` through a port.
- Console inherits the persistent child start and end rows through that same `yi-tui` reducer,
  including entry-zero replay; its sidebar's separate live-status cache is unchanged.
- A drag copies the words under it, without Yi's rails and gutters, over OSC 52.
- A right-click opens a menu for what is under it: a message (Copy, Copy as plain text or raw
  JSON, Quote, Inspect; on a prompt Re-ask from here and Rewind to here, the conversation or it and
  its files; on an answer Fork here, a side session beside the chat; Open in ▸ each app `open` in config.json
  names, run by the daemon on the message saved as markdown),
  a pane (close, zoom, split) or a sidebar session (open, open beside, attach, pin); ⌥c opens it for the
  focused pane or session. A verb that never applies is absent, one blocked now is greyed with
  its reason, and a row with a key names it. With more than one pane in a tab, the focused pane's
  title carries `✕` and its close key where the title leaves room, and a sibling's a bare `✕`;
  a mark closes its pane on a release that did not drag. The palette and the menu take every
  press while open and lift the kitty images of the panes they cover.
- A status change notifies over OSC 9 or kitty OSC 99 once it holds for 1 s: an approval in a chat
  that is not the focused pane, always. The console asks the terminal to report focus (DEC 1004),
  and while its window is not in front it also says an approval in the focused chat, a question (the
  chat's own or a child's), a failed turn and a finished one, each with its first line of
  words. Notices due together go out 1.1 s apart, for a terminal that takes one a second: approvals,
  then questions, failures and finishes, and a question answered before its turn is not said. A key
  or the window's return drops those still to come. A finish is said for the turns the chime plays
  for, once the work rests, and `console.sound: false` silences both. None of these is written into
  a chat, and a terminal that reports no focus gets only the first. A turn this console
  prompted plays one short chime through the platform's player when it ends, watched or not,
  unless `console.sound` is false or the run is headless. Desktop and the phone do the same for
  the turns sent from them, the phone with the system's sound and a notice.
- The full sidebar opens with New session and Search (the palette), then PINNED, the pinned
  sessions in pin order (⌥p, ⌘⇧K or the menu; the daemon's ledger keeps a pin), then one group
  per workspace, the console's own root first: a header with the root's name, a fold mark and a
  `+` that starts a session in that root, over its unpinned sessions ranked blocked, done and
  unseen, a red gate (heard by an open or parked chat), working, idle, then by recency, two lines
  a row (name; what it needs or is doing, its list, its age). A click on a header folds the group
  for this console only; a folded header still shows a session that needs you. A done session
  stays loud until focused; a poll never clears it. The rail keeps the same order, pinned first,
  a blank row between workspaces and no headers. Sessions started in one directory share an
  accent and each keeps its own identicon, seeded by its id; a child wears its parent's accent.
  A working or blocked session's avatar plays its state loop at 15 fps in place of its identicon.
- The palette filters actions, chats and, from two letters on, the lines of the folder's files that
  `_yi/search` finds: Enter on a line opens its file there, Enter on the files row opens the search
  pane with the same words. An action sits on screen once: the hint row or the header row, never an
  empty pane as well.
- ⌥⇧N, or `in <path>` in the palette, starts a chat elsewhere: a checkout git lists for the project
  (as it stands, claiming no lane; the project folder itself is named, a chat's own lane, held or
  free, is left out), a known project, or any folder of the daemon's machine, listed by `_yi/folders`.
  A console joined to another host lists no checkouts and says so.
- ⌥⇧A, or Attach to the prompt on a session's menu, sets another chat in the focused chat's draft
  as one mark; the prompt carries its title and its `history://` address, never its words. A draft
  holds twelve attached things, each of at most 8 KiB with the cut named in the prompt; a review
  comment over that is refused in its box. A mark is whole or gone: an insert inside one goes after
  it, and a delete that touches one takes all of it, the paste's and the picture's too.
- A session is titled once by the summarizer after its first turn (`_yi/name`); the first
  prompt stays its name until then, and the daemon's ledger keeps the title.
- The focused session's console OSC 2 title is `Yi >` its label while ready, `Yi !` while
  `Blocked`, and `Yi` plus the same 250 ms pulse while `Working`; both surfaces read one
  `TabMark` table. `DoneUnseen` is ready, not attention. The label is the summarizer's title.
  Background jobs and child sessions do not keep the parent title pulsing after its run ends.
- ⌘⇧R opens Review beside a session: its scope is the uncommitted work (`_yi/changes`, where
  pieces are ticked and committed; the first shown while there is any), the lane's branch against
  its merge base with main (`_yi/branch_diff`, run by the worker), the last turn, or the session
  (`s` cycles; a session with no git base shows its own edits). Each file names the todo that was running when
  it changed, reads that changed nothing are counted, the header carries the claims and the
  landing, and `l` lands the branch as `/land` under the session's title. What a review cannot take
  back is asked about on screen first and done by `y` alone, since a held key comes as presses: `l`,
  `B` (stop bringing main in), `0` (start a clash over) and `u` (put a piece back). Any other key,
  a paste or a click takes the question back. ↑/↓ selects a file and `w` asks the
  worker (`_yi/why`) for each hunk's `yi why` chain: blame, commit, todo, goal. ↵, or a press on
  a line's number, comments on a line: the comment is drawn under it and waits in the chat's draft
  as one mark, which the next prompt replaces with the place, the words and the line. The comment
  keeps the line's text from when it was opened: after an edit it is drawn under the nearest line
  within 50 with that text, else above the file's lines with its old number. A resumed
  session's replay fills Review's edits and reads, and the notebook's cells, as live frames do; a
  replay from entry 0 counts the turns itself and restarts the notebook. Ordinary cell updates
  preserve a reader's scroll position; only opening or a full replay resets it to bottom.
- ⌥h over an open file, a picked file in Review or `t` on one in Files shows its timeline
  (`_yi/history`): the changes on the left, on the right what the picked one did or, with `c`,
  how it differs from the file now. ↵ puts that version in the editor and `b` the one before it,
  unsaved and undone in one step. ⌥l names the change that wrote the caret's line (`_yi/why`).
- ⌥⇧F opens the lists pane beside a chat, one list at a time (`s` cycles): the findings, read from
  the todos, the goal's discoveries and the claims no todo carries; the last turn's steps, timed from
  the entries the session stored; the last 40 tool calls with 20 lines of output each, then the tail
  of the worker's log, read from the daemon's machine by `_yi/read log://worker` on opening and on
  `r`, never polled. ↵ opens a row in place and `a` puts it in the chat's draft. Filing, dismissing
  and merging a finding stay the desktop's: that triage lives in the app, on no wire. A list is
  built when its chat's entries, goal, todos or claims changed and never while the chat rests; the
  trace keeps its rows and reads only the new entries, and a draw lays out only the rows on
  screen.
- ⌘Y (⌥y) opens a terminal pane beside the focused one, running `$SHELL` in the focused
  session's working directory (its lane worktree once `_yi/workdir` names one), else the
  console's root. The PTY is the console's own: no daemon state, nothing on the socket. The
  child is `yi __pty <shell>`, which calls `setsid` and `TIOCSCTTY` through safe `rustix` calls
  and then execs the shell, so no `pre_exec` and no unsafe code. `vt100` parses the master; the
  pane paints its cells with their colours and attributes, the wheel reads its scrollback, and
  a resize is `tcsetwinsize`. A focused terminal takes every key but ⌘ chords, ⌥ arrows and the
  ctrl+b table; a paste is bracketed when the child asked. Closing the pane sends SIGHUP to the
  shell's process group; a shell that exits leaves its pane titled `[exited N]` until closed.
- ⌥, or the gear in the sidebar's bottom row opens Settings beside the focused pane: a Session
  tab over the session's live options (`d` keeps one as the default), a tab per group of every
  config default, each row saying when a saved change applies, a Keys tab listing every
  chord, which replaced the keys overlay, and a Providers tab that lists login status and pastes
  a key into the login store. An edit saves at once or names why it was refused.
- ⌘⇧B or ⌥w opens a browser pane beside the focused one, at the last `http://localhost:*` or
  `http://127.0.0.1:*` URL the session's transcript holds, else with its URL bar open. `yi-browser`
  finds the installed Chrome or Chromium (`browser.path` overrides), else the headless shell `yi
  plugin add chrome` pins; with none and no `browser.path`, it runs that add once, off the frame
  loop, every pane showing its `[installing …]` row, then its error line. It starts Chrome
  headless with `--remote-debugging-pipe` through `yi __fds`, which moves the pipe to fds 3 and
  4 and execs it, and speaks CDP as NUL-ended JSON. `Page.startScreencast` PNGs go to kitty as `f=100` undecoded,
  on two ids per pane far above the orb and avatar ids; the screencast restarts after each
  main-frame navigation. Clicks, drags, the wheel and keys map to `Input.dispatch*`, the cell
  centre in CSS pixels at the terminal's cell size; ⌘, ⌥, ctrl+b and ctrl+c stay the console's.
  No Chrome, or a terminal without kitty graphics, is a `[…]` row in the pane naming the fix.
- ⌥d opens the session's debugger beside the focused pane, and closes it: the controls, the line
  the program stands on, variables, watches, frames, threads, breakpoints, output and a prompt.
  F5 starts or continues, ⇧F5 stops, F10, F11 and ⇧F11 step over, in and out, from an editor
  panel too, where F9 or a press in the gutter sets a breakpoint. ↑/↓ and the wheel pick a row,
  enter opens it. The pane never opens by itself; a stop moves only an editor panel already open.
- State: `PaneContent{Session, Markdown, Diff, Notebook, SessionDiff, Terminal, Editor, Settings, Browser, Debugger}`,
  `SessionStatus{Blocked, Working, DoneUnseen, Idle, Unknown}`, `SidebarMode{Rail, Full}`,
  `Link{Connecting, Connected, Disconnected}`, `Mode{Normal, Prefix, Navigator, Menu}`
- Owner: [`lib.rs`](../crates/console/src/lib.rs), [`model.rs`](../crates/console/src/model.rs)
- Settled by: D95, D96, D112, D113, D141, D201, D276, D264, D267, D271

### 17.5 Desktop
The Mac app is `desktop/`: its own cargo workspace, never a member of Yi's (its lock holds 461 packages,
most of them Rune's, against Yi's budget of 23 direct and 174 transitive), a client of `yi serve` over the ACP socket. Of Yi's code it
reads only `yi-types`, `yi-browser` and `yi-orb` (the thought-orb its chat draws, as the TUI's), by path; it takes Rune as a pinned git revision of the
owner's fork, and gates itself with `desktop/justfile`. Yi's gates read none of it; the repository-wide
ones take four exemptions: the mirror's address substitutions, the scan's journey fixtures, two blobs,
the spelling check's wire recordings.
Its scenes need a Mac with a GPU, so only a Mac runs its whole gate. The nightly release cross-builds
it for Apple silicon on the forge's Linux runner, through zig against the macOS SDK's link stubs, and
ships the sealed bundle as a signed archive that `yi update` installs over `~/Applications/Yi Desktop.app`.
- Owner: [`desktop/docs/architecture.md`](../desktop/docs/architecture.md), [`desktop/docs/deps.md`](../desktop/docs/deps.md)
- Settled by: D603, D604

## 18. Dependencies and size

- Owner: [`Cargo.toml`](../Cargo.toml), [`deny.toml`](../deny.toml),
  [`check_manifests.py`](../scripts/guardrails/check_manifests.py). Settled by: D31, D48, D69, D71,
  D74.

### 18.1 Rules
- Every dependency, path crates included, is declared once in the root `[workspace.dependencies]`;
  a crate's `[dependencies]` entry is `{ workspace = true }` (`check_manifests.py`).
- Every external entry sets `default-features = false` and names its features.
- A crate on the §18.5 list enters the graph only through a `wrappers` exception in `deny.toml`
  scoped to that crate.
- `cargo deny check` enforces the license allowlist, the §18.5 bans, `multiple-versions = "deny"`
  (7 skips), yanked advisories, and no unknown registry or git source, over four targets
  (aarch64/x86_64 darwin and linux-gnu) with dev-dependencies excluded. `cargo machete crates`
  fails on a declared dependency no code uses.
- Adding a crate edits §18.3, `deny.toml` where a ban or wrapper applies, and
  `docs/size-ledger.md` in one commit.

### 18.2 Profiles
`release` is cargo's default (no `[profile.release]`), unwinding intact. `dist` ships and is
what §18.6 measures: `inherits = "release"`, `opt-level = "z"` (also for
`package."*"`), `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`,
`debug = false`, `incremental = false`; on macOS the `yi` binary of a release-derived profile links with `-no_function_starts` (`crates/cli/build.rs`). `scripts/build_dist.sh` builds it.

### 18.3 Allowed dependencies
| Crate | Features | Used by | Reason | Alternative considered |
|---|---|---|---|---|
| `serde` | `derive`, `std` | types | every wire and disk shape (§20) | hand-rolled JSON: compat correctness matters more |
| `serde_json` | `std`, `preserve_order` | all but orb, permission | JSON with key order kept, so a session file round-trips byte for byte | same |
| `agent-client-protocol-schema` | `unstable_protocol_v2`; no `schemars` | acp, console | the ACP v2 wire shapes, so Yi stops hand-writing a protocol another team versions (§17.2); pulls `anyhow` (scoped wrapper in `deny.toml`), `serde_with`, `strum`, `derive_more` | the full `agent-client-protocol` crate (96 crates with futures, tracing and uuid, a runtime Yi does not use); keeping `yi-types::acp` (every protocol revision a hand edit) |
| `tokio` | `rt`, `sync`, `time`, `macros`, `process`, `io-util`, `net`, `signal`; no `rt-multi-thread` | ai, kernel, loop, runtime, acp, tui, cli | provider streams, kernel sockets, scheduler timers, a daemon, worker or client stopped by a signal | `smol`: `zeromq` is tokio-shaped |
| `ureq` | `tls` | ai, oauth, mcp-cli, kernel, cli | blocking HTTP and SSE to providers, OAuth, MCP HTTP, the uv download, the release tarball; bundled webpki roots only, because `native-certs` linked CoreFoundation into every command's startup, a flat ~13.05M instructions per command: 33.8% of `--version`, 8.3% of `ask` | `reqwest` (hyper stack), `native-tls` (openssl on Linux), `native-certs` (keychain CAs, a corporate-proxy CA, at that startup cost) |
| `h2` | — | ai | HTTP/2 Connect to Cursor's agent `Run` method; the server rejects HTTP/1.1 | `reqwest` / `hyper` (banned); `ureq` (HTTP/1.1) |
| `rustls` | `std`, `tls12`, `aws_lc_rs` | oauth | post-quantum key exchange on every provider, OAuth, MCP and release-download leg, with the one shared config in `oauth::tls`; `aws-lc-sys` is the one `-sys` exception accepted by the owner | `ring` (no post-quantum algorithms; rustls deprecated it) |
| `http` | `std` | ai | request type `h2`'s handshake takes | hand-rolling header frames |
| `bytes` | — | ai | body buffers `h2` sends and reads | `Vec<u8>` copies at the crate boundary |
| `zeromq` | `tokio-runtime`, `tcp-transport` | kernel | Jupyter DEALER/SUB channels | `zmq`: libzmq FFI |
| `hmac` | — | kernel | Jupyter message signing | — |
| `snow` | `default-resolver` | acp | Noise `XXpsk0` pairing keyed by SPAKE2 over a typed code, then Noise `KK` between pinned keys, for a host reached through the relay (#2773); pulls RustCrypto's `chacha20poly1305`, `aes-gcm`, `blake2` and `curve25519-dalek` 4, and `rand_core` 0.6 beside zeromq's 0.9 (a `deny.toml` skip) | `rustls` with pinned raw public keys: a TLS stack and its certificate plumbing for a two-party exchange, with no pre-shared-key mode to bind the typed code |
| `ring` | — | acp | HKDF-SHA256 from the SPAKE2 key to the pairing pre-shared key and from the code's public tag to the rendezvous id, SHA-256 of a host key, and the system random source for codes; already linked through `ureq`'s TLS | the `hkdf` crate, which `spake2` now links: `ring` came first and also hashes host keys and draws codes |
| `spake2` | `getrandom` | acp | SPAKE2 over the eight-character pairing code before Noise `XXpsk0` (#2851): whoever watches the relay's plain join line gets one live guess per attempt, not a value to search offline; 0.4.0, the last release (RustCrypto; 0.5 is a pre-release), no RustSEC advisory, its `curve25519-dalek` 4, `rand_core` 0.6 and `sha2` 0.10 already linked through `snow`, so `spake2` and `hkdf` 0.12 are the two new crates | a slow key step (PBKDF2, shipped then cut: a fixed salt let one table of all 2^40 codes, about 69,000 RTX 4090-hours, serve every later pairing); a salt from a ten-minute time window (tables for future windows can be bought ahead); a longer code (twelve characters to put the table out of reach, against the owner's eight) |
| `sha2` | — | types, oauth, permission, runtime, kernel | message signing, permission digests, PKCE, plan digests, the release digest | — |
| `xxhash-rust` | `xxh32` | tools | hashline tags | — |
| `globset` | — | permission, tools, runtime | permission patterns, file tools | `glob`: no brace sets |
| `regex` | `std`, `perf`, `unicode-case`, `unicode-script` | tools, runtime | the `grep` tool and watcher match patterns; the Age and break-property tables stay out | — |
| `thiserror` | `std` | types, oauth, session, permission, tools, mcp-cli, kernel, runtime, ai | typed errors at crate boundaries (§19) | `anyhow` (banned) |
| `lexopt` | — | cli | argument parsing | `clap`: size and startup |
| `miniz_oxide` | `with-alloc` | orb, ai, kernel, tui, runtime, compress | zlib for the kitty orb's `o=z` frames; inflates the build-time-packed model catalog, Python runtime, logos and the runtime's prompts, the uv archive, the release tarball, a tree plugin's zip (`yi plugin add chrome`) and a gzip Content-Encoding on the Codex token response; the CRC-32 in `yi-types` serves the token, tarball and PNG paths and the gzip container in `yi-compress` serves the token and tarball paths, read in-tree rather than by `unzip`, which the CI image lacks | `flate2`: wraps this crate or `libz-sys`; `t=t` temp-file transmission |
| `ratatui` | `crossterm`, `scrolling-regions`, `underline-color` | tui, console | terminal rendering | — |
| `tui-textarea` | `crossterm` | tui, console | the composer | — |
| `pulldown-cmark` | — | tui | Markdown rendering | — |
| `syntect` | `parsing`, `regex-fancy`, `dump-load` | tui | syntax highlighting on the pure-Rust regex engine, over bat's grammars cut at build time; `vendor/syntect` patches its manifest to four Unicode tables | `onig` (C engine, banned) |
| `unicode-width` | — | tui | terminal cell width | — |
| `rustix` | `fs`, `std`, `stdio`; `pty`, `termios`, `process` in console and acp; `process` in browser (`geteuid`, `test_kill_process`, `kill_process_group`), tools (`kill_process`, `kill_process_group`, `test_kill_process_group`, `getpgid`) and cli (`set_dumpable_behavior`, Linux; `getrlimit`/`setrlimit` on open files); `event` in runtime (`poll` on a terminal that hung up); `net` in acp (TCP keepalive on a relay link, which std cannot set) | permission, tools, browser, console, runtime, cli, acp | a stop signals a command's group and tree itself, since `sh` and `ps` are what a machine out of processes cannot start; `unlinkat` through the parent the read gate opened with no link on its path, so a parent swapped to a link after the judgement deletes nothing behind it (#964); the terminal pane's PTY pair, its window size, `setsid` and `TIOCSCTTY` in the `yi __pty` shim, and the SIGHUP to a closed pane's process group (#1378); the same PTY pair in the daemon for a far client's shell, with `getsid` over the process list and the kill of every process of the shell's session when its session or the daemon ends (#2842); `dup2` in `yi __fds`, which puts Chrome's CDP pipe on fds 3 and 4 without a `pre_exec` (#1379); `PR_SET_DUMPABLE` 0 at `yi`'s start on Linux, so a command the model runs cannot read the provider key from `/proc/<yi>/environ` or `mem`; the soft open-file limit raised to at most 10,240 at `yi`'s start, since a daemon worker at macOS's 256 failed every spawn (#2927); 0.38, the version crossterm already links | an `unsafe` libc call (breaks `forbid(unsafe_code)`); `/dev/fd/N/name` (macOS resolves no name under a directory descriptor); `chdir` into the parent (process-wide); `portable-pty` (wraps libc in unsafe and spawns through `pre_exec`) |
| `landlock` | — | cli, Linux only | a contained command restricts itself through the kernel's ruleset calls and execs, with no `unsafe` in Yi: `rustix` has no Landlock calls, and doing them by hand needs `syscall` | hand-written syscalls under `#![forbid(unsafe_code)]`: refused; bubblewrap: a setuid or user-namespace helper CI containers lack |
| `vt100` | — | console (tui: dev) | the terminal pane's screen: a parsed cell grid with attributes, scrollback, DECCKM and bracketed-paste state (#1378) | `alacritty_terminal` (an event loop and a larger tree); a hand-rolled VT parser |
| `os_info` | host details only; default features off | runtime | reproduce the pinned Codex 0.180.0 public client's OS fields in its user agent, discovered lazily only on Codex traffic | hand-maintained per-platform probes, which would drift from the reference's formatting and fallback behavior |
| `png` | default features off | tui | decodes a tool-result PNG to box-shrink it to its cell block before the kitty upload | `image`: pulls the whole codec tree; `zune-png`: slower on both benchmark machines |


Dev: `vt100`, `proptest` (types, runtime), `rand_core` 0.6 (acp: fixed SPAKE2 scalars for the recorded pairing), `rmcp` with `server`, `transport-io`,
`macros` (mcp-cli's reference server). Build: `miniz_oxide` (ai, kernel, tui, runtime, compress) packs embedded assets; `two-face`, `syntect` with `dump-create` and `serde_json` (tui) cut bat's grammar set.

### 18.4 Features
Only `yi-cli` declares features: `default = ["tui"]`, `tui = ["dep:yi-tui", "dep:yi-console"]`.
`check_manifests.py` fails on a feature outside its per-crate allowlist.

### 18.5 Banned
`deny.toml` `[bans].deny`: `reqwest`, `hyper`, `openssl-sys`, `native-tls`, `git2`,
`libgit2-sys`, `gix`, `clap`, `anyhow`, `once_cell`, `rand`, `lazy_static`, `textwrap`, `toml`,
`onig`, `onig_sys`, `tracing-subscriber`. `aws-lc-sys` is excepted through `rustls` for that key exchange. Wrapper exceptions: `once_cell` through `rustls`, `once_cell` through `rustls`,
`ureq`, `zeromq`, `syntect`, `tracing-core` (the `h2` client logs through `tracing`); `rand` through `zeromq`.

### 18.6 Budgets
| Budget | Limit | Measured as | Gate and baseline |
|---|---|---|---|
| direct deps | 23 | distinct non-`yi-` names across every crate's `[dependencies]`, optional ones included | `check_deps_budget.py`, `baselines/deps_budget.json` |
| transitive deps | 176 | distinct non-`yi-` names in `cargo tree -e normal --workspace` | same |
| `yi --version` | 5.0 ms | minimum of 50 `hyperfine -N` runs after 10 warmups on the dist binary | `check_startup.py`, `baselines/startup_ms_budget.json` |
| `yi ask --model faux/faux-1 hi` | 178.0 ms | the same, under a scratch HOME (kernel prewarm off) in an empty cwd under `target/` with `GIT_CEILING_DIRECTORIES` above it, so no lane is claimed | same; `--selfcheck` proves each entry can fail on a stand-in binary |

The startup gate runs only after a dist build; a failed build fails it. A reading over budget prints
`warn startup (…) (warning only, not blocking)` and passes, since machine load decides it; missing
hyperfine, a hyperfine error or a missing or unknown budget entry still fails. Under `--fast` both are
skipped by a printed line. When `CI` is set, startup and the dist build are skipped because a
shared runner cannot resolve the wall-clock budget (D68). Local full guardrails build the dist
binary and measure startup.

## 19. Code style (HAR)
The enforced rules for Rust in `crates/`; production lines are those no `#[cfg(test)]` attribute
covers, and the attribute covers the one item after it, to its matching brace or its `;`.

- Settled by: D49, D55, D109.

| Rule | Gate |
|---|---|
| `#![forbid(unsafe_code)]` on every crate root | rustc; no script checks the attribute is present |
| clippy denies `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `unreachable`, `await_holding_lock`, `await_holding_invalid_type` (`std::sync::MutexGuard`, `RwLockReadGuard`, `RwLockWriteGuard`), `disallowed_methods`; `unwrap`/`expect` are allowed in tests | `[workspace.lints.clippy]`, [`clippy.toml`](../clippy.toml); `just lint` runs clippy `-D warnings`, again over yi-cli without the `tui` feature, and `fmt --check` |
| disallowed methods `std::process::Command::new`, `std::time::SystemTime::now`, `String::truncate`; each call site carries a scoped `allow` | same |
| panic budget 0: no `.unwrap()`, `.expect(`, `panic!(`, `todo!(`, `unimplemented!(` in production lines | `check_panic.py`, `panic_budget.json` |
| `#![deny(clippy::string_slice)]` on every crate root outside the shrink-only pending list (`ai`, `context`, `kernel`, `mcp-cli`, `runtime`, `tools`) | `check_manifests.py`, `string_slice_pending.json` |
| fallible crate boundaries return `thiserror` enums; `anyhow` is banned | `cargo deny` (§18.5) |
| ids and units that cross a module get a newtype (`Tokens`, `Bytes`, `JobId`, `TreeId`, `PrNumber`, console `SessionId`) | review; no gate |
| a comment run is ≤ 2 lines (a line-1 license header is exempt) and the over-cap count may not grow; comment volume outside `crates/types` may not grow | `check_comments.py`, measured at the fork point, raised in the change file |
| a comment opening with `Word:` uses a closed grant, `Incident:` or `Invariant:`; a comment under 8 words once its decision ids are stripped is rejected | `check_comments.py` |
| `rustdoc::broken_intra_doc_links = "deny"`; `private_intra_doc_links` is allowed (D55) | `cargo doc --workspace --no-deps --document-private-items` in `check_guardrails.sh` |
| a dist build aborts on panic | the §18.2 `dist` profile |

## 20. Schema stability
- Every `Serialize`/`Deserialize` derive lives in `yi-types`; no other crate's `[dependencies]`
  names `serde` (`check_manifests.py`, §21).
- A shape changes only through a reviewed diff of `baselines/schemas.lock`, which maps
  `<file stem>::<Name>` for every `pub struct` and `pub enum` in `crates/types/src` to its source,
  comments stripped and whitespace collapsed. `check_schemas_lock.py` fails on a removed, added or
  changed shape until `--update`, which lands in its own commit (§21).
- Unknown data survives where the shape allows it: structs carry `#[serde(flatten)]` maps
  (38 in `crates/types/src`); open wire enums end in `#[serde(untagged)] Other(String)` (e.g.
  `AcpShowOutcome`, `SpanKind`) or a `#[serde(other)]` unit variant.
- Config structs in [`config.rs`](../crates/types/src/config.rs) and `LanesConfig` in
  [`lane.rs`](../crates/types/src/lane.rs) set `deny_unknown_fields`: an unknown key is an error.
- Golden fixtures in [`crates/types/tests/fixtures`](../crates/types/tests/fixtures) are added,
  never deleted; no gate checks deletion.
- Owner: [`crates/types/src`](../crates/types/src),
  [`check_schemas_lock.py`](../scripts/guardrails/check_schemas_lock.py)

Versions: the session file is §4.1 (`Entry` and `Content` are internally tagged; an unknown entry
type, content block type or stop reason decodes to `Other`, kept raw); permission state
`SessionPermissionState.version`, default 2; the session todo list `format`, 2, where an absent
format is 1 and migrates on read (D282); kernel venv `BOOTSTRAP_SCHEMA = 1` (§9.1); ACP
`protocolVersion` at `initialize` (§17.2).

## 21. Guardrails
`scripts/guardrails/check_guardrails.sh` runs every gate below in parallel and prints the reports
in launch order. `just check` is `lint`, `guardrails` and `test`. On the forge each runs whole. Elsewhere
each runs what the branch changed can turn red (`scripts/local_scope.py`): clippy on the changed crates, the
tests that name what changed, a tool's self-test when the tool changed, the dist build and `startup` when a
dependency did, and no `cargo doc`; `GATE_ALL=1` runs it all. The pre-commit hook runs `cargo fmt --check` and
`--fast`, which reads sources and compiles nothing: it also skips `growth`, `machete` and `deny`. The size ceilings (crate, test, comments, growth) are measured at the branch's fork point
(`git merge-base origin/main HEAD`) and raised by a `raise:` line in its change file; every other
baseline lives in `scripts/guardrails/baselines/`, and a gate's `--update` records its growth.

| Gate | Enforces | Baseline |
|---|---|---|
| `check_manifests` | folder `x` is crate `yi-x`; workspace version, edition, license, rust-version, lints; deps `{ workspace = true }`; feature allowlist; string_slice roots (§19); `serde`/`serde_derive` only in `yi-types` (§20) | `string_slice_pending.json` |
| `check_boundaries` | each crate's `yi-*` deps are in its allowlist, and a `yi-*` dev-dependency past it is in the `[dev]` table; unknown crate, stale entry or stale `[dev]` edge fails | `boundaries.toml` |
| `check_filenames`, `check_glob_reexport`, `check_orphans` | no `part_N.rs` or `_NN.rs` source file; no `pub use …::*` or `use super::*` in production lines; no write-only `pub` field or enum variant field (a literal sets, only a read or a pattern binding reads, a test is no reader), no yi-types shape production code never names, no baseline without a reader (D109) | — |
| `check_commit_style` | subjects on `HEAD --not origin/main`: one imperative line, ≤ 72 chars, no assistant trailers; a baseline modification never shares a commit with code (a deletion rides with the gate that stopped reading it; merge commits exempt) | — |
| `check_panic`, `check_comments`, `check_schemas_lock` | §19, §20 | `panic_budget.json`, the fork point, `schemas.lock` |
| `check_deps_budget`, `check_startup` | §18.6 | `deps_budget.json`, `startup_ms_budget.json` |
| `check_file_size`, `check_fn_size`, `check_crate_size` | a `src/` file ≤ 1,200 production lines (§19), and one past 1,000 may not grow past its fork-point count; a function ≤ 150 lines, counted by braces; per-crate `src/` lines ≤ the fork point's plus `raise: crate <name> +N` | the fork point |
| `check_duplication` | no 15-line normalized window repeated across production `.rs`, and no 6-line one across `crates/*/src/**/*.md` and shipped `SKILL.md` files, `yi:schema` blocks skipped; in `crates/*/tests` no 15-line window copied more often than at the fork point | the fork point |
| `check_test_size`, `check_test_tiers` | total `crates/*/tests` lines plus inline `#[cfg(test)]` lines in `src/` ≤ the fork point's plus `raise: tests +N`; every `#[ignore]` carries exactly the `just journeys` tier-2 reason | the fork point |
| `check_env_surface`, `check_blob_size` | every `YI_*` name in `src/`, tests, scripts, workflows and the justfile is declared, every declared name is read, at most 40 declared; no tracked file > 512,000 bytes outside the allowlist | `env_vars.json`, `blob_allowlist.txt` |
| `check_public_surface` | after the mirror's exclusions and substitutions no file matches a deny pattern (D172) | `scripts/mirror/{exclude,replace,deny}.txt` |
| `check_scan` | pinned zizmor over workflows, gitleaks over tree/PR diff/rewritten mirror history, and vendored-rule Semgrep over Python and production Rust; new rule ids and counts above baseline fail; local tool/cache misses announce a skip and CI refuses them | `scan.json` |
| `check_request_budget` | system-prompt and tool-table bytes; tool-surface texts and hashes (D188) | `request_budget.json`, `tool_surface.json` |
| `check_behavior` | faux-cassette behavior cases: a locked pass never fails (D76) | `behavior_baseline.json` |
| `check_prompt_examples` | Python in prompts and skills awaits every `yi` coroutine call | — |
| `check_growth` | net `src/` growth over the fork point past 150 lines needs `growth: +N <memo>` in the change file, past 2,000 a `decision:`; full run only | the fork point |
| `check_changes` | a change is a file under `docs/changes/` in the header format; a branch never edits the `version:` line, a changelog row, a decision row, an ADR or a change file main holds | — |
| `check_pr_metadata` | PR title as `check_commit_style`; a feature or over-band PR names an open, sized issue (D106); CI only | — |
Zizmor and Semgrep run through pinned `uv` packages; gitleaks is a checksum-verified release binary.
They are development tools, not Rust crate dependencies, so §18.3 gains no dependency rows.

Also run: `codespell`, the `python/yi_runtime` unittests, `evals/selftest.py`, each script's
`--selfcheck`, `cargo doc` (§19), `cargo machete` and `cargo deny` (§18.1); a missing tool fails
its gate except the announced local offline `check_scan` skip, which CI refuses.
Settled by: D68, D70, D76, D91, D106, D109, D172, D188.


## 22. External GitHub intake

Stages 0 through 2 admit only explicitly configured GitHub logins into a manual,
stateless intake path. The canonical forge and its review loop remain private.
No schedule, webhook, database, persistent commit map, direct GitHub merge or
arbitrary-contributor mode exists. Server-side branch and draft writes stay
disabled until stage 3 installs the `run-ci` hold; stage 2 proves those writes
only through injected transports, so no contributor code runs before an owner
action.

`scripts/intake/allowed.json` maps each login to its immutable GitHub user id
when known, exact author and committer emails, SSH public-key fingerprints,
per-login commit/file/line/byte caps and dependency permission. The starting
caps are 20 commits, 40 files, 4,000 added-plus-deleted lines and 150,000 raw
patch bytes. `allowed_signers` holds only the corresponding principals and
public keys. Startup recomputes every fingerprint from the public key and
refuses drift. A missing key fails closed. Adding or rotating a contributor is
an owner-authored forge change; intake itself denies this registry. Max's login
is unknown and is not guessed.

One run rewrites canonical main once through `scripts/mirror/rewrite.sh`, the
same helper used by `scripts/mirror/sync.sh`. The helper retains filter-repo's
ephemeral `filter-repo/commit-map`; absence is `intake: mapping: filter-repo
emitted no commit-map`. A mirror merge-base must map to exactly one Forgejo
commit. The importer fetches and pins the full head, requires linear history,
verifies every commit locally against that login's signer file and recomputes
the diff with `git diff --no-renames --binary --full-index`. GitHub's
`verification` badge is diagnostic, never proof.

Twenty-four ordered checks return `ALLOW` or one typed `intake: …` refusal.
They cover allowlist and base shape, signatures, identities, pinned head, all
four caps at the cap and the cap plus one, unique mapping and linear history,
the composed review/mirror/intake wall (compared case-insensitively, since the owner builds on a case-insensitive disk; both sides of a rename; any `.cargo` directory), symlinks, submodules, executable-bit
transitions, binary data, LFS, hostile filenames, secrets,
mirror replacement literals, network literals (URLs, IPs, `localhost`, hostnames on common TLDs, and a hostname on any TLD that follows `@`, is an scp or rsync `host:` destination, is the first argument of a network command, or carries a port; a file extension such as `go` or `toml` is a file in `name.ext:42`, and `rs`, `md`, `py` or `sh` count only on a well-known port), `unsafe` blocks, items and attributes, build-time execution (a `build.rs`, a manifest's `build` key or `[build-dependencies]` section, a `proc-macro` crate, and `vendor/`, denied whole because the workspace patches a dependency from it),
dependency edits, both sides of a delete, and strict application. `build.rs` is always denied. Secret
scanning uses the unmodified `scripts/mirror/deny.txt` patterns with no fixture
ignore. Filenames reject traversal, absolute paths, controls, backslashes,
case-fold collisions and non-ASCII/confusables. Application runs `git apply
--check --whitespace=error`, then `git apply --index` with the same whitespace
rule; no three-way merge or rename guessing is permitted. A bare hostname on a rarer TLD, even quoted, with no port, `@` or command beside it, and a host on `rs`, `md`, `py` or `sh` on a port outside the well-known list, are not seen by the network check (`row.id`, `"response.failed"` and `main.rs:4444` read the same); the lens and the review read them.

The final lens alone is non-deterministic. It receives only the bounded diff
inside an escaped `yi-external trust="untrusted"` fence through `yi ask
--no-tools`. The flag installs an empty session tool table, and the provider
request therefore carries no tool table. Lens output is
`{"refusals":[{"path","line","reason"}]}`. The host accepts only added diff
lines, fails closed on invalid output or transport failure, and lets the lens
add but never remove a refusal.

Dry-run prints one `ALLOW` or exact `REFUSE` per open PR, following the PR list to its last page, and wraps the transport
so every write raises. A passing injected import creates one squash commit and
deterministic branch `gh/<login>/<number>-<sha8>`, re-reads the head and current
main before push, and emits a deterministic draft with `external` and
`autofix:hold`, never `run-ci`, `live` or `autofix`. Its body fences GitHub prose
as untrusted data. The audit comment records full head/base/import ids, branch,
rule hashes, every decision, actor and any override. A refusal names every line it refused and an
override carries all of them, so an owner cannot waive a hit that was never shown. Overrides authenticate the
owner, re-pin the full head, accept only one of `commits`, `files`, `lines`,
`bytes`, `network-literal`, `unsafe` or `lens`, rerun every other check and are
recorded with reason and original refusal.

`scripts/intake/bridge.py --selfcheck` runs in guardrails over real GitHub REST,
real SSH-signed object and real mirror-history fixtures. Each hostile case
changes one part and is seen red by disabling its check. The T2
`scripts/intake/journey.py` uses real git and fake HTTP for dry-run refusal,
strict import, deterministic draft/audit, the `run-ci` hold and landing
feedback. Stage 3 makes `pr.yml`, `title` and `plugins-live` wait for the owner's
`run-ci` on an `external` PR, which asks for a disposable `external` runner;
until ops registers that label the job queues and contributor code never runs.
Stage 4 comments `landed as <mirror-sha> on Forgejo`, closes the GitHub PR and
ships the poll workflow inert (its cron line commented). Token provisioning and
all live permission experiments remain outside these stages.
