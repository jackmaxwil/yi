---
version: 0.1540.0
issue: Closes #3059
raise: crate runtime +30, crate types +44, tests +24, over-cap +1, comments +4
cut: desktop/crates/panes/src/changes/pane.rs | listed.retain(|commit| commit.at >= since); | a commit made after the chat began is not the chat's unless its branch is past its base
shares: #3050 its far source edits sit in other functions of far.rs than listed()
shares: #3055 that one changes Host::call in far.rs, this one listed(); neither touches the other
ledger+: desktop app | Changes lists only the commits on the chat's branch past its base made since the chat began; with none, the folder's recent commits under "Recent commits in <folder>" (`changes::pane::tests::a_chat_that_made_no_commit_lists_the_folders_recent_ones_as_such`, `git::commits::tests::only_a_branchs_commits_past_main_are_ahead`, T0)
---
Changes no longer files main's merges under a chat's name. "Commits in this chat" lists only
commits on the chat's branch past its base, made since the chat began: the ones its checkout
made. A chat that made none, such as one whose checkout still sits at its base, lists its
folder's recent commits under "Recent commits in ~/Development/yi" instead. On a phone the host's
listing carries `ahead`, marked by `git rev-list <base>..HEAD`, as the Mac's own log marks it.
