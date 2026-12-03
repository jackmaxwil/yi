---
ledger~: console settings pane | a typed row opens its editor | a typed row opens its editor, the Models tab is cards grouped by job (Chat, Helpers, Search) with a sentence each, Main model merging `model` and `models.primary`, a role picked by fuzzy search over the models the daemon lists in `_yi/settings` and the tuning rows folded under Advanced (`a`), and a helper left unset (advisor, selector, rewriter, suggester) flagged on the page and named in a solo session's start notice
issue: Closes #2597
cut: none crates/console/src/settings.rs
raise: comments +14, crate acp +8, crate console +992, crate runtime +28, crate tui +3, crate types +36, tests +175
---
ledger~: console settings pane | a typed row opens its editor | a typed row opens its editor, the Models tab is cards grouped by job (Chat, Helpers, Search) with a sentence each, Main model merging `model` and `models.primary`, a role picked by fuzzy search over the models the daemon lists in `_yi/settings` and the tuning rows folded under Advanced (`a`), and a helper left unset (advisor, selector, rewriter, suggester) flagged on the page and named in a solo session's start notice
The Models tab of the console settings page is redrawn as cards grouped by job (Chat, Helpers, Search), each with a plain sentence saying what it does. `model` and `models.primary` are one Main model card, saved to `models.primary` only when that key is already set. The tuning rows fold under Advanced (key `a`). Each role is picked by fuzzy search over the models you have a key for, the same matching `/model` uses. Typing narrows the list, up and down choose, enter saves, and a `provider/id` that is not listed can still be typed in whole.

A role that does nothing until named (advisor, selector, rewriter, suggester) shows `⚠ not set` with what stays off, for example `no next-prompt line`. A solo session start prints one line naming the roles left unset and pointing at Settings > Models, so a missing suggester is seen at once instead of never.

The daemon's `_yi/settings` answer carries a `models` list of `provider/id` strings; a save answer leaves it out.
