---
version: 0.1515.0
issue: Closes #3014
cut: desktop/crates/phone/src/root.rs | let set = word(tokens, "phone.themes", "Theme").on_press_tx(themes); | themes are a Settings group on a phone; New chat's row keeps only the way to the list
cut: desktop/crates/phone/src/root.rs | struct Listing(bool); | New chat is told apart from the list by the narrow view's screen, not a flag back also had to set
cut: desktop/crates/panes/src/compact.rs | thread.title.as_deref().unwrap_or(thread.id.as_str()) | a session is named by `Wire::name`, its title or first words or New chat, never its id
cut: desktop/crates/panes/src/thread_list.rs | thread.title.as_deref().unwrap_or(thread.id.as_str()) | a session is named by `Wire::name`, its title or first words or New chat, never its id
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
cut: none desktop/crates/panes/src/settings/pane/groups.rs
cut: none desktop/crates/ui/src/kit/key_hint.rs
---
A phone moves like an iPhone app and shows its Settings as an iOS list (the owner's simulator
session of 2026-12-13).

- Back goes up a level, not to the last page. Each screen has a fixed parent: a chat's back is
  the session list, a child agent's is its parent's chat, a panel opened from All goes back to
  All, and an open Settings group goes back to its list. The session list, All and the bar's
  tabs are top levels and draw no back arrow; a swipe in from the left does what the arrow
  does. The session list comes back at the scroll it was left at.
- New chat is one press from the session list's header and from All, and the bar under New chat
  opens the panel it names. New chat no longer carries a Theme button: themes are in Settings.
- The lock goes the frame Face ID passes, not a fade later.
- A pop-up menu taller than the room above it keeps below the status bar and the Dynamic
  Island: the narrow view keys its safe area and the in-window menu keeps inside it.
- A press on a project's heading in the session list folds its threads under it, a chevron
  saying which way it stands; the folded projects are kept in the settings file, so the Mac's
  sidebar folds the same way.
- A session the server has not named yet is called New chat, then by its first words, never by
  its id.
- A pinned row's pin is a finger's size on a phone.
- A phone's Settings is a list of groups on two quiet cards, the app's and Yi's, each row an
  icon, the group's name, what its settings hold in words ("2 of 3 on", a model's short name;
  unset and repeated values left out) and a chevron. No group is lit until one is picked. A
  group opens alone under its own title, its rows giving a setting's name and what it does
  beside its value, a long value cut with an ellipsis so the name stays. Every view under
  the list has a way back to it. The Mac is unchanged.
- A finger's theme draws no keycaps or key chords anywhere, Settings' search, the composer's
  improve row and the asks included: a phone has no keys to press.
- Trace and Themes have glyphs of their own, apart from Settings'.
