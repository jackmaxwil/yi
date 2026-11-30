---
version: 0.1157.0
issue: Closes #2461
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none docs/sdk.md
cut: none python/yi_sdk/src/yi_sdk/__init__.py
cut: none python/yi_sdk/src/yi_sdk/_core.py
cut: none python/yi_sdk/src/yi_sdk/aio.py
cut: none python/yi_sdk/tests/record.py
raise: tests +6
ledger+: yi-sdk Python package | `connect(socket)` reaches a running `yi serve` over its unix socket with the same protocol core and both twins: `sessions()` lists the daemon's sessions; a session the program creates takes prompts, and its `approve=` function judges only asks from the program's own runs; a session it joins by id or exact listed name is watched and nudged (`events()`, `pending()`, `steer`, `cancel` on the run in flight), and prompting or reconfiguring it raises `NotYet` until a prompt has its own end record (#2460); a turn another client's prompt lands inside ends `shared`, a queued prompt whose run ahead is cancelled ends `dropped`, and closing detaches
---
`yi_sdk.connect(socket)` reaches a running `yi serve` instead of starting a private `yi acp`. It never starts a daemon and raises `Failed` naming `yi serve --socket <path>` when nothing listens; with no argument it joins the daemon at `$HOME/.yi/daemon.sock`, the person's own, and the docs say a program doing so acts on real sessions. On today's wire a prompt has no end record of its own, so a program cannot tell its run from a person's on a shared session, and the stage is narrowed to what holds without one. A session the program creates (`session(cwd=...)`) takes `prompt` and `start`; its `approve=` function is consulted only for asks raised in the program's own runs, `None` or a raised exception sends nothing, a refusal another client made never reaches its `Answer`, and `approve="ask"` with no function is refused at the call. A session it joins by id or by its exact listed name is watched and nudged: `events()` tails every client's runs from the call on, `pending()` lists this session's unanswered asks, and `Session.steer`/`cancel` act on the run in flight, the person's; `prompt`, `start`, `approve=` and `on_ask=` there raise `NotYet` naming #2460, and the mode words, `model=` and `thinking=` raise `NotYet` because they would change the person's session. Use case 19 is therefore watch and nudge until #2460. A turn whose prompt waits behind another run refuses `steer` and `cancel` and sends nothing; it ends `dropped` if that run is cancelled, and `shared`, with its text so far, if another client's prompt lands inside it. A connection the daemon closes raises `Failed` saying so. Closing detaches and cancels nothing. Every daemon example takes the socket as its argument. The live tests start a real daemon in a temporary home with a loopback chat-completions endpoint as its model, refuse to run if the default socket would be the outer home's, and stop the daemon and its workers after each test. #2461
