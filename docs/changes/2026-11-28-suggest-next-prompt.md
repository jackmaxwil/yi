---
version: 0.1187.0
issue: Closes #2433
growth: +697 one small model role, its one-line reply cleaner, the `_yi/suggest` request, and one state machine in yi-tui that both the solo screen and the console run. Weighed and left out: a `tui.suggest` toggle (naming the model is the switch, as for the rewriter), piggybacking the line on the main model's answer (it would bill every turn's output), and reusing the word-completion ghost (the console reads that ghost as owning Tab).
ledger+: TUI | after a turn that ended normally, an empty composer, no popup and two seconds with no key, a model named in `models.suggester` proposes one line of at most 100 characters, dimmed in the box; Enter sends it (not in the first 300 ms), Space puts it in the box to go on, Backspace or Esc dismisses it until the next turn ends, and any other key dismisses it and does its usual thing
cut: none crates/runtime/src/title.rs
cut: none crates/console/src/app.rs
cut: none crates/console/src/app/rewrite.rs
cut: none crates/runtime/src/rewrite.rs
shares: #2490 both add a config key and a settings row; this adds `models.suggester` only
shares: #2489 both touch the ACP session meta and the console chat; this adds the `suggester` flag only
shares: #2483 both register a module in crates/runtime/src/lib.rs and crates/acp/src/lib.rs; this adds `suggest` only
shares: #2480 both add a typed `_yi/` method reply; this adds `_yi/suggest` only
shares: #2475 both change the TUI composer and input path; this adds the suggestion state only
shares: #2449 both add a config key and a settings row; this adds `models.suggester` only
shares: #2446 both edit crates/types/src/config.rs; this adds the `suggester` role only
raise: crate acp +63, crate cli +12, crate console +174, crate runtime +213, crate tui +240, crate types +19, tests +511, comments +12
---
`models.suggester` turns on next-prompt suggestions (#2433). The role is built in yi-cli like the rewriter, held on the session, and asked through `AgentSession::suggest_prompt`, which reads the last person message and the last answer, fences them as data, and books the call as `side:suggest`. The reply is cleaned to one visible line that fits whole, or none: `NONE`, an empty reply, a `/command` and a line past 100 characters are all no suggestion.

yi-tui holds the state (quiet, armed, asking, showing) in the composer and asks only after a stopped turn, two idle seconds, an empty box and nothing else on screen. It is drawn in the box's dim style and never in the word-completion ghost, so the console's Tab still switches zones. The console forwards the ask over `_yi/suggest` and learns the feature from `suggester` in the open result and the `_yi/config` update. A failing suggester says so once a session.

Risk and rollback: before downgrading, remove `models.suggester` from `~/.yi/config.json`. Older versions reject this unknown config key and cannot load the config while it remains.
