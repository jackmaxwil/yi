---
version: 0.1407.0
issue: Closes #2768
growth: +313 the nine rows of the design's console inventory gated on one `remote` seam: about 95 production lines in app/remote.rs and 35 at the call sites, the rest are the five unit tests that live in src because they drive private App methods; weighed for deletion: a per-row `if remote` at each call site instead of one module (more lines, the notices scattered), a daemon-side `_yi/open` refusal (needs the attach client's identity, #2764), and a worker fetch for `_yi/show` (a new verb; the refusal note names the way round it)
raise: crate console +303
raise: crate cli +50
raise: comments +8
raise: tests +223
shares: #2656 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2688 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2691 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2705 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2726 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2728 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2729 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2730 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2736 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2740 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2741 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
shares: #2781 this adds a few call-site lines that ask the new remote module; it changes none of that PR's logic
ledger=: console joined to another machine | 17.4 | core | M | M | a console whose `ConsoleOptions.remote` names the home sends the checkout's workspace id (`git config yi.workspace`) as `_meta.yi.workspace` when it has one, and the path alone when it has none; its Files tree is off with a notice naming ⌥y, its terminal pane is `ssh -t` into the session's directory on the home, a worker's `_yi/show` of a file is refused with a note, Open with is refused by name, a permission ask's title ends `· paths on <host>` and the settings page is titled `Settings on <host>` (`drive::a_console_joined_to_another_daemon_says_what_it_cannot_show`, T0)
---
A console joined to another machine's daemon no longer reads this machine as that daemon's. A new session sends the checkout's workspace id in `_meta.yi.workspace`, read from the checkout's own `git config yi.workspace`, so the home can start it in its own checkout; a checkout with no id sends its path alone until `yi bind` can mint one. The Files tree is off and its notice says the files are on the home and that ⌥y opens a terminal there. The terminal pane runs `ssh -t` into the session's directory on the home. A worker's `_yi/show` of a file or a page file is refused with a note telling the agent to quote the lines instead, since the console cannot read the home's disk. Open with is refused by name, because it would start the app on the home's screen. A permission ask's title ends `· paths on <host>`, and the settings page is titled `Settings on <host>`. The console learns it is joined from `ConsoleOptions.remote`, which `yi --on HOST` sets.
