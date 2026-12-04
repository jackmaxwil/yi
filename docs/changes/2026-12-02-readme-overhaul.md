---
version: 0.1245.0
issue: Closes #2541
cut: none README.md
cut: none docs/KEYS.md
cut: none docs/sdk.md
shares: #2363 both add lines to scripts/guardrails/check_guardrails.sh; this one adds two docs_reference runs beside check_intent, a different line, so it merges mechanically
keep: README.md | curl -fsSL https://raw.githubusercontent.com/jackmaxwil/yi/main/scripts/install.sh \| bash | the owner's install block, restored once already after a land-fix cut it
keep: README.md | yi                                   # the console; --solo: one chat | the owner's quick start, restored once already after a land-fix cut it
keep: README.md | flowchart TB | the owner's architecture chart, restored once already after a land-fix cut it
keep: README.md | \| plugin \| version \| what it gives the model \| | the owner's plugin table, restored once already after a land-fix cut it
---
The README is rewritten for a first-time reader: what Yi is, how to install and start it, the three
ways to use it (the terminal, Yi Desktop and a program through `yi ask`, ACP or yi-sdk), how to sign
in by how you pay, the kernel, plans and subagents with a glossary, what keeps it safe, local
models, plugins and skills, configuration and automation. It drops from 674 lines to 343.

The detail it held moved, unchanged except for links, into `docs/guide/`: `how-yi-works.md` (the
kernel, plans, subagents), `lanes.md`, `advisor.md`, `memory.md`, `mcp.md`, `claude-code.md`,
`automate.md` (scripting, `yi rpc`, ACP) and `sessions.md` (Pi v4 files). Nothing is deleted
outright; `cut: none` says so.

Eight claims that no longer held are corrected where they now live: kernels wait for a slot only
when `node.slots` is set, ACP is the upstream schema crate 1.17 rather than a hand-checked alpha
subset, yi-sdk exists, `claude`, `openai-codex`, `antigravity` and `lyber` sign in without a
profile file, the plugin table lists all eight pinned programs, a plan todo must be split or
rescoped after its second red check, the kernel Python is 3.11 to 3.14, and Claude Code memories
import at session start. The guides also name Landlock beside Seatbelt and the `/mcp` page.
`docs/desktop/README.md` no longer says the app is unlanded and runs it from `desktop/`.

`docs/README.md` is the front door to the documentation, in five groups: Get started, Guides,
Reference, Build on Yi and For contributors. Get started has three new pages under `docs/start/`:
a first session, signing in by how you pay, and installing Yi Desktop, with a still of the app at
`docs/media/desktop.webp` (the `shell/everything` scene, 128,552 bytes). Four new guides cover local
models, recipes and supervisors, customizing, and troubleshooting.

`docs/reference/` holds the command line, configuration, slash commands and plugins, rendered from
the tables the binary reads (`commands.rs`, `settings.json` and the keymap, the slash table,
`plugin.rs`). `scripts/guardrails/check_docs_reference.py` fails when a page differs from its
rendering and names the command that renders it, `--write`; its `--selfcheck` changes each table
in turn and fails unless the stale page is named. `docs/KEYS.md` moves to `docs/reference/keys.md`.
`docs/sdk.md` now opens its install section with a checkout, which works from the public mirror,
ahead of the private forge's package index.
