---
version: 0.1550.0
decisions: D908
issue: Closes #3148
growth: +305 finished subagent expiry adds the grace deadline, the sweep and wake, the roster countdown and the close control; removed the scrollback table projection, `Cell::Agents` and the old scrollback card suite
raise: crate cli +12
raise: crate console +74
raise: crate tui +218
raise: crate types +1
revives: 2026-12-11-terminal-child-panes.md crates/console/src/app/mouse.rs
decision: a finished subagent table stays in the live layer and leaves after tui.subagentLingerS (default 20 s) or the header X | finished rows are live status, and the durable record is the child transcript and the parent tool result | remove the expiry deadline and restore the scrollback cell in app/children.rs
ledger~: TUI child cards | a family lands in scrollback as one `Cell::Agents` table built from the record alone once every open child has ended and its spawning cell has settled | the family table lives in the live layer, its header counts down and carries a top-right ✕, and finished rows leave on the deadline, the X, focus or hover
shares: #3145 subagent table plumbing overlaps the separate permission-test fix
shares: #3141 config, settings and console plumbing overlap an unrelated feature
shares: #3139 console model and lib overlap a separate console change
shares: #3137 config, settings and console plumbing overlap an unrelated feature
shares: #3136 config, settings and shell plumbing overlap an unrelated feature
shares: #3134 config and settings overlap an unrelated feature
shares: #3127 console drive test and port overlap an unrelated fix
shares: #3125 input, mouse and settings overlap an unrelated feature
shares: #3122 YI_DESIGN section overlaps an unrelated doc change
shares: #3117 YI_DESIGN section overlaps an unrelated doc change
shares: #3069 console drive test overlaps an unrelated test change
cut: none crates/tui/src/app/asks.rs
cut: none crates/tui/src/app/children.rs
cut: none crates/tui/src/app/children/tests.rs
cut: none crates/tui/src/pick.rs
cut: none crates/tui/src/render.rs
cut: none crates/tui/src/roster.rs
cut: none crates/tui/tests/asks.rs
cut: none crates/tui/tests/child_rows.rs
cut: none crates/tui/tests/pick.rs
cut: none crates/tui/tests/tui_e2e.rs
cut: none docs/YI_DESIGN.md
---

A finished subagent's row no longer stays in the TUI forever. Each terminal child update
stamps `grace_until` from `tui.subagentLingerS`, the shared tick sweeps deadlines through one
`retire_task`, and `expiry_wake` brings the frame at the exact deadline without touching wall
time. Focus, hover, the `/agents` popup and a console child pane hold expiry and resume a fresh
window; the header's top-right `✕` dismisses finished rows immediately while running siblings
stay. The table is live chrome only, so no scrollback cell survives to be cleared.
