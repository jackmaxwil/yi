---
version: 0.1522.0
issue: Closes #3032
cut: none desktop/crates/ui/src/term/view.rs
ledger+: desktop app | a shell's menu leads with Copy (while text is selected) and Paste; on a phone a held finger keeps a selection for that menu, and Paste types the clipboard into the shell (`term::view::tests::a_shells_menu_leads_with_copy_and_paste`, `term::view::tests::a_held_finger_keeps_the_selection_for_copy`, `root::tests::a_paste_on_a_phone_is_typed_into_the_shell_shown`, T0)
---
A shell copies and pastes on the phone (the owner's simulator session of 2026-12-13).

- A shell's menu leads with Copy and Paste: Copy while text is selected, Paste always.
- A press on a shell keeps its selection until the finger moves or lifts, so the menu a held
  finger opens copies what was selected; before, the press cleared it on the way down.
- The phone's root takes a paste and hands it to the shell that has the keyboard: Rune gives a
  paste only to the root, so Paste typed nothing. With the lock grace (#3023), the Allow Paste
  prompt no longer locks the app and takes the shell's focus with it. Both roots take a paste
  through the one handler, `term::view::paste`.
- Copy with nothing selected, as when the selection went between the menu opening and the
  press, does nothing; it used to fall through to Paste.
