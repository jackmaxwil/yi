---
version: 0.1660.0
issue: Closes #3321
raise: comments +4, crate console +147
raise: tests +117
cut: desktop/crates/panes/src/code_view/head.rs |     let most = if touch(tokens) { 2 } else { 1 }; | a phone's path takes four lines, and two with large text
cut: desktop/crates/panes/src/code_view/head.rs |     let file = Address::new(Kind::File, path).ok()?; | a file outside the folder has no sign to the tree
cut: none desktop/crates/app/src/shell/view/tests/phone_file.rs
---
**A menu over an ask.** While a file's menu or a right-click menu lies over the window, no key answers
a waiting ask or question, wherever the keyboard is: in the chat's box, on the card, on its Allow
button, or nowhere, where the Mac's menu bar took the key for its own Allow Once. Return and ⌘Return
used to allow the command and Escape to deny it. Escape closes the menu now, and neither denies nor
stops the turn. Nothing else under a menu hears Return either, so words in the box wait.

On the phone the row over the keyboard stays where the finger left it when a line comes over the
file; it went back to its start, so a finger on its way to Rename hid the keyboard. A path is whole
on up to four lines, and on two with text more than 1.15 times the usual size, so a small phone keeps a
line of the file over its keyboard. A file outside the project folder has no sign to the file tree.

Find counts the text the agent just wrote, and Previous and Replace work in it, also where fewer
matches are left than the one that was shown. "All files" takes the words and
the two switches and drops what the search panel was left with: regular expression, folders,
exceptions. "This file" is gone from the find bar.

In the terminal a file that is open already belongs to the chat that opened it last, or whose agent
last showed it, so Changes is that chat's; one with words not saved stays with the chat that keeps
them. Of a file open in two tabs of the workspace it is the one shown that moves. What a
slow language server says names Restart, as the menus do.
