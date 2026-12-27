---
version: 0.1518.0
issue: Closes #3017
shares: #2943 it adds the pairing crates (snow, spake2, hkdf, sha2) to desktop's Cargo.toml, Cargo.lock and deps.md; this branch moves only the Rune pin's rev in those files, and its other shared files come from #3012 and #3015 below it
shares: #2939 it adds the same pairing crates to desktop's Cargo.toml, Cargo.lock and deps.md; this branch moves only the Rune pin's rev there, and its other shared files come from #3012 and #3015 below it
cut: none desktop/crates/panes/src/chat/composer.rs
cut: none desktop/crates/app/tests/popup.rs
cut: none desktop/Cargo.toml
cut: none desktop/crates/app/src/shell/view/tests/plus.rs
cut: desktop/crates/panes/src/script_pane/pane/draw.rs | fn capital(name: &str) -> String { | the script column capitalises through logs::desc::capitalised, the one helper
cut: desktop/crates/panes/src/settings/pane/scenes.rs | fn capital(word: &str) -> String { | the mockup setting capitalises through logs::desc::capitalised, the one helper
---
The phone's composer is one line, its draft stays with its session, and a select-all holds (the
owner's simulator session of 2026-12-13).

- A prompt sent empties the box, even when the field gave up the keyboard as the finger landed on
  Send: the pane's kept copy of the draft is emptied with it, so the words do not come back.
- A draft stays with its session: when the pane follows another session, each keeps its own.
- On a phone the composer is the plus, the box and Send on one line. The model chip and the
  improve line leave the row for the plus menu: a Model row that opens the picker, naming the
  model and effort in use, and an Improve row with the length in use. Each plus-menu setting is
  one row with its own list. Send is a circle level with the plus on the box's last line. A
  Mac's composer is unchanged.
- Desktop pins Rune at fork `dc2d14f9`, which shows UIKit an app-side change only between its
  will-change and did-change calls, so a hardware ⌘A in the phone's composer keeps its
  selection instead of UIKit putting the caret back. The fork commit is on the public
  `yi-desktop` branch and descends from the old pin `f574cf0f`.
