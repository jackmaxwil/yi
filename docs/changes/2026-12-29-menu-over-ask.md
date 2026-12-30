---
issue: Closes #3321
raise: comments +2, crate console +75
raise: tests +52
cut: desktop/crates/panes/src/code_view/head.rs |     let most = if touch(tokens) { 2 } else { 1 }; | a phone's path takes the lines it needs, and two only with large text
cut: desktop/crates/panes/src/code_view/head.rs |     let file = Address::new(Kind::File, path).ok()?; | a file outside the folder has no sign to the tree
cut: none desktop/crates/app/src/shell/view/tests/phone_file.rs
---
**A menu over an ask.** While a file's menu or a right-click menu lies over the window, no key answers
a waiting ask or question, also with the keyboard in the chat's box or on the card. Return and
⌘Return used to allow the command and Escape to deny it. Escape closes the menu now, and neither
denies nor stops the turn.

On the phone the row over the keyboard stays where the finger left it when a line comes over the
file; it went back to its start, so a finger on its way to Rename hid the keyboard. A path is whole
on as many lines as it needs, and is cut to two only with text more than 1.2 times the usual size.
A file outside the project folder has no sign to the file tree.

Find counts the text the agent just wrote, and Replace works in it. "All files" takes the words and
the two switches and drops what the search panel was left with: regular expression, folders,
exceptions. "This file" is gone from the find bar.

In the terminal a file that is open already belongs to the chat that opened it last, or whose agent
last showed it, so Changes is that chat's; one with words not saved stays with the chat that keeps
them. What a slow language server says names Restart, as the menus do.
