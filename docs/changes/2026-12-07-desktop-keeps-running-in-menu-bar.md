---
version: 0.1368.0
decisions: D827
issue: Refs #2789
decision: Yi Desktop keeps running behind its menu-bar status item when its last window closes; Quit Yi in the item's menu, ⌘Q or the Dock's Quit ends it | the owner, 2026-12-07: "Make menu bar stay open when Yi desktop app closes", so running agents, their asks and the notices keep going with no window up; this reverses the first look's quit on the last window | drop `keep_running` from `root::main` and quit again from `windows::hub::closed` when no window is up
ledger+: desktop app | ; closing the last window leaves the app, its agents, waiting asks and menu-bar status item running, the item's Show all windows or the Dock icon brings the window back, and Quit Yi in the item's menu, ⌘Q or the Dock's Quit ends it (`windows::hub::tests::closing_the_last_window_keeps_the_app_running_until_it_quits`, `menubar::tests::the_status_menu_lists_what_needs_you_and_the_first_ask_allows_once`, T0)
---
Closing Yi Desktop's last window no longer quits the app. The process keeps running with its status item in the menu bar, so agents keep working, an approval they wait on stays waiting rather than being answered cancelled, and notices still arrive. The item's menu (or a click on the Dock icon) brings the window back with what it showed. The menu gains a Quit Yi row; it, ⌘Q and the Dock's Quit end the app as before, answering any waiting approval cancelled.
