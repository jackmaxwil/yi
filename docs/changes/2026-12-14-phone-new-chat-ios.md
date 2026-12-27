---
version: 0.1537.0
decisions: D899
issue: Closes #3056
shares: #3050 its phone tests and start.rs sit beside this stack's in separate functions; neither rewrites the other's
shares: #3057 it adds host listing to hosts.rs and its own phone tests; this adds hosts::chip beside hosts::bar and touches neither
cut: desktop/crates/panes/src/new_chat/view.rs | true => (Form::Pane, "Describe it, or paste an error", PHONE_GREETING), | the owner asked for a blank box on a phone, as an iOS message field is
cut: desktop/crates/phone/src/root.rs | .child(hosts::bar(win, &hub)); | Hosts is the right end of the top row on a phone, not a row of its own
cut: none desktop/crates/phone/src/root/tests.rs
cut: none desktop/crates/phone/src/root/tests/far.rs
decision: a phone's New chat draws its own folder menu, and the Mac keeps the system's | the in-window popup a phone gets from Rune lists titles only, and the owner asked for each folder's place under its name, a folder glyph and More… past six recents | route the phone's chip back through tx.popup_menu in new_chat::view::projects
ledger+: desktop app | a phone's New chat box starts blank and grows to two fifths of the room above the keyboard before it scrolls; its folder chip is a capsule opening a menu of six recent folders over where each sits, the current one checked, More… and Other folder; Hosts is the right end of New chat's top row and the Sessions heading, with a dot while connected (`root::tests::folders::the_folder_chip_opens_an_ios_menu_of_six_folders`, `root::tests::a_long_draft_grows_new_chats_box_to_two_fifths_of_the_room`, `root::tests::hosts_is_the_right_end_of_new_chats_top_row_and_the_lists_heading`, T0)
---
A phone's New chat reads as an iOS compose screen. The box starts blank, with no hint in it.
A long draft grows a line at a time to two fifths of the room above the keyboard, then scrolls
inside; while there is a draft, the greeting steps aside so the box stays clear of the keyboard.
The project chip is a small capsule with a folder, the name and a chevron, and it opens a menu
only as wide as its rows: up to six recent folders, each with a folder glyph and the place it
sits dimmed under its name, the current one checked, More… when there are more, a divider, and
Other folder on this Mac…. Hosts no longer takes a row: it is the right end of New chat's top
row and of the Sessions heading, a screen glyph and the host's name with a dot while connected.
