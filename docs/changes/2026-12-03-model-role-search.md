---
version: 0.1291.0
decisions: D778
ledger~: console settings pane | a typed row opens its editor | a typed row opens its editor, the Models tab is cards grouped by job (Chat, Helpers, Search) with a sentence each, Main model merging `model` and `models.primary`, a role picked by fuzzy search over the models the daemon lists in `_yi/settings` and the tuning rows folded under Advanced (`a`), and a helper left unset (advisor, selector, rewriter, suggester) flagged on the page and named in a solo session's start notice
issue: Closes #2597
decision: Enter in a model search saves the model the list highlights; a typed `provider/id` is saved only when no listed model matches it | typing `openai/` to narrow the list and pressing Enter saved `openai/`, a model that does not exist, while the screen highlighted a real one | reversible by letting `search::key` in yi-console prefer a whole typed route again
cut: none crates/console/src/settings.rs
growth: +1138 measured by check_growth.py against fork 7b1f6472. Weighed for deletion: reusing the old table row and a free-text box (rejected, it is the unusable page the owner asked to replace), mounting the solo TUI model picker in the console (rejected, yi-console may not depend on yi-runtime, so the model list rides the settings answer instead). About 620 of the lines are the new cards module, which replaces the table drawing for one tab only; the search keys, tab strip and role table moved out of settings.rs to keep it under the file ceiling.
raise: crate acp +8, crate console +1052, crate runtime +30, crate tui +12, crate types +36, tests +305, comments +14
shares: #2594 both edit crates/console/src/app/settings.rs, crates/console/tests/chrome.rs and crates/types/tests/settings.rs in different functions (#2594 the theme's card colour switches, this the settings answer's model list and the wheel test's starting tab); whichever lands second merges main
shares: #2607 both edit crates/tui/src/app/bridge.rs's spawn_runtime_bridge (#2607 one command arm in the runtime loop, this the start notice sent before it); different lines
---
The Models tab of the console settings page is redrawn as cards grouped by job (Chat, Helpers, Search), each with a plain sentence saying what it does. `model` and `models.primary` are one Main model card, saved to `models.primary` only when that key is already set. The tuning rows fold under Advanced (key `a`). Each role is picked by fuzzy search over the models you have a key for, the same matching `/model` uses. Typing narrows the list, up and down choose, enter saves, and a `provider/id` that is not listed can still be typed in whole.

A role that does nothing until named (advisor, selector, rewriter, suggester) shows "Pick a model" beside an open amber dot, and the page's status line counts the helpers left off. A solo session start prints one line naming the roles left unset and pointing at Settings > Models, so a missing suggester is seen at once instead of never.

The daemon's `_yi/settings` answer carries a `models` list of `provider/id` strings; a save answer leaves it out.
