---
version: 0.1590.0
decisions: D926, D927
issue: Closes #3188
decision: Yi Desktop opens no panel by itself: a session opens as it was left, a new one is the chat alone, a panel belongs to the session it was opened in whatever its kind, and new work is a button in the chat ("Changes 3") | the owner, 2026-12-22: "why does it feel like random panels are opening all the time?", then "Build it" to "Build it so no panel opens unless you open it?"; replayed on a real saved layout, a folder with uncommitted work gave Changes 1,349 of 1,786 points in every session. It replaces "Add a quiet tab" and "Stay with the window" of 2026-11-21 (desktop/docs/layout.md, section 12) | give `PaneKind` back its table of kinds that arrive and `Windows::opens_alone` its fallback to it; the panes a session keeps are unchanged by either
decision: when a panel opens beside it the chat keeps at least half the window, or what it had if that was less | the owner, 2026-12-22, "Build it" to "Chat always keeps at least half the window when a panel opens, unless you drag it smaller"; before, a kept layout's tracks could leave the chat a quarter | delete `grid/step/room.rs` and its one call in `step::apply`
shares: #3141 it moves the sky's drawing through the same views; that draft waits on its engine change and merges main when it goes on
cut: desktop/crates/core/src/pane.rs | pub const fn arrives(self) -> bool { | no kind of panel opens by itself, so none is named as one that does
cut: desktop/crates/core/src/command/by_kind.rs | item(PANE_NEVER, "Never open by itself", Icon::Stop, Hint::Chosen), | with nothing opening by itself the row had nothing to turn off; a `never` line an older build wrote is passed over
cut: none desktop/crates/core/src/grid/step/rules.rs
cut: none desktop/crates/app/src/shell/view/tests/panes.rs
cut: none desktop/crates/app/src/shell/view/tests/replay.rs
cut: desktop/crates/core/src/grid/windows.rs | Some(thread) if !kind.wide() => Scope::Sessions(vec![thread]), | a panel about this Mac belongs to the session it was opened in too, or Containers opened in one shows in all
cut: none desktop/crates/app/src/shell/view/tests/opens.rs
cut: none desktop/crates/app/src/shell/view/tests/places.rs
cut: none desktop/crates/core/src/grid/step.rs
cut: none desktop/crates/core/src/grid/step/carry.rs
cut: none desktop/crates/core/src/grid/step/opening.rs
cut: none desktop/crates/core/src/grid/step/resting.rs
cut: none desktop/crates/core/src/grid/step/sessions.rs
cut: none desktop/crates/core/src/settings/store/tests.rs
cut: none desktop/crates/panes/src/chat/pane/environment.rs
cut: none desktop/crates/panes/src/has.rs
cut: none desktop/crates/ui/src/shown.rs
cut: none desktop/docs/architecture.md
cut: none desktop/docs/layout.md
---
Yi Desktop opens no panel unless the person opens it, asks the model to show something, or has said "Always open here". A session opens as it was left, with the same panels and the same tab in front, after a restart too; a new session is the chat alone, and a panel opened in New chat goes with the session it becomes. A panel closed in a session stays closed there. Panels of every kind but Settings and Themes belong to the session they were opened in; "Keep across sessions" still keeps one everywhere.

What a chat made is a small button over its message box: "Changes 3" for the files its own calls wrote, "IPython 1" for its pictures, "Report". A press opens the panel, and a panel already open has no button. The count reads every file a patch names, with or without a tag, and counts a file named by its whole path and by its place in the folder once; the Environment's list of outputs reads the same.

Opening a panel leaves the chat at least half the window and on its own side. Turning to another session is one step: nothing slides in or out after it, the last folder's files and changes are not shown under the next one, and a Terminal panel out of sight keeps its running shell.
