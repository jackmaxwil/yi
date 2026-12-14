---
version: 0.1521.0
issue: Closes #3029
shares: #3018 it changes the composer's rows in files/pane.rs, and adds composer tests to the app's phone tests and root/tests.rs; this branch changes only a Files row's drag and adds long-press tests
shares: #3028 it adds All and bar tests to the app's phone tests and a keyboard test to root/tests.rs; this branch adds long-press tests
shares: #3025 it changes the phone test harness's start and join helpers in root/tests.rs; this branch changes the long-press tests and their hold helper
shares: #3026 it changes one test helper in root/tests.rs; this branch changes the long-press tests and their hold helper
cut: none desktop/crates/panes/src/files/pane.rs
cut: none desktop/crates/phone/src/root/tests.rs
ledger+: desktop app | on a phone a held finger opens a thing's menu as a right-click does: a Files row's (not a drag), a project header's (a new chat in its folder) and the shell's; the menu names no keys and drops the ⌥ footer (`root::tests::a_long_press_on_a_project_header_opens_its_menu_and_does_not_fold_it`, `shell::view::tests::phone::a_long_press_on_a_files_row_opens_its_menu_and_not_the_folder`, `shell::view::tests::phone::a_long_press_on_a_shell_opens_its_menu`, T0)
---
A held finger on a phone opens a thing's menu, as a right-click does on the Mac (the owner's
simulator session of 2026-12-13).

- A held Files row opens its menu. Before, its drag to attach took the hold, and the lift opened
  the folder as a tap.
- A held project header opens its menu, whose New chat here starts a session in that folder; it
  no longer folds the project.
- A held finger on the shell opens its menu.
- A row's menu on a phone names no key chords and drops the footer about ⌥.
- A held diff line is looked up by its whole key: Rune writes a key holding `/` escaped, and the
  lookup took it for a file named `%2F…`.
- The tests hold a finger for 48 frames, not for wall-clock time, so a loaded machine that draws
  fewer frames no longer lifts the hold as a tap (#3011).
