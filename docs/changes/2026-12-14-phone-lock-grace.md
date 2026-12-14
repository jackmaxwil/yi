---
version: 0.1514.0
decisions: D895
issue: Closes #3023
shares: #3015 it moves the narrow view's back and on_pane in root.rs and its tests in root/tests.rs; this branch changes the lock's poll in root.rs and the lock tests
shares: #3018 it adds composer tests to root/tests.rs; this branch changes the lock tests
shares: #3019 it adds terminal tests to root/tests.rs; this branch changes the lock tests
shares: #3022 it changes the long-press test's hold loop in root/tests.rs; this branch changes the lock tests
shares: #2943 it adds the hosts screen to root.rs's view and poll; this branch adds only the switcher's cover at the end of view
cut: desktop/crates/phone/src/root/lock.rs | if !active && gate.lock == Lock::Open { | going inactive no longer shuts the lock; only a background past the 30 s grace does
decision: an open phone locks again only after more than 30 s in the background; a shorter trip away, or a system prompt over the app, comes back without Face ID | the owner's simulator session: Allow Paste and a glance at another app each asked for Face ID and lost the shell's focus and the paste, while the switcher's picture stays covered either way | set lock::GRACE to zero
---
The phone locks only after it was in the background for more than 30 seconds. A system prompt
such as Allow Paste made the app inactive for a moment, and that alone shut the lock: Face ID
came back and the lock screen replaced the app, taking the shell's focus and a paste with it.
Inactive now only covers the app for the app switcher's picture, drawn over the app so its
focus stays.
