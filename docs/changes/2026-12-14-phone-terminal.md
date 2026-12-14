---
version: 0.1510.0
issue: Closes #3016
shares: #3018 it is stacked on #3015 and carries its compact.rs and phone test changes; this branch adds the Terminal revive and its own tests there, and merges main after both land
shares: #3015 it rewrites compact.rs's back and bar and adds navigation tests to the two phone test files; this branch adds the Terminal revive to compact.rs's `go` and its own tests, and merges main after #3015 lands
shares: #2943 it adds pairing tests to phone/src/root/tests.rs; this branch adds one test there, that the bar offers Terminal before any command ran
shares: #2939 it adds pairing tests to phone/src/root/tests.rs; this branch adds one test there, that the bar offers Terminal before any command ran
cut: desktop/crates/panes/src/terminal/states.rs | "Open a new tab with + to try again.", | a failed or ended shell carries a Start a new shell button instead of sending the reader to find a +
---
The phone's Terminal starts, restarts and types like a phone app (the owner's simulator session
of 2026-12-13).

- Terminal stays in the phone's bar in a session that has run no command: the phone starts a
  shell on the host from any session, so its button no longer comes and goes.
- A shell that ended, or could not start, says so and offers a button that starts another, on a
  phone and a Mac alike, instead of telling the reader to open a new tab with `+`. A state's
  source line reads in the body font, not code.
- A start the host refuses is tried once more on its own before its error shows; a second
  refusal is said.
- Opening the Terminal tab lands on a live shell: a live one is attached to again, and one that
  died is hung up and replaced with no press.
- A tap on the shell raises the iPhone's keyboard, and a row of keys over it gives what the
  keyboard lacks: Esc, Tab, the arrows, `|`, `~`, `/` and a held Ctrl.
