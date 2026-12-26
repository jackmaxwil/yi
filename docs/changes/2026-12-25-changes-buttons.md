---
version: 0.1600.0
issue: Closes #3221
shares: #3141 its lines in the Changes panel are ones main has since; this fix is in how a row and its button are named, which that draft leaves alone
cut: none desktop/crates/panes/src/changes/pane.rs
cut: desktop/crates/panes/src/changes/pane/lines.rs | let commit = format!("commit:{}:", self.open); | a row's section is named by `row_of`, which the buttons ask too
---
In Yi Desktop's Changes panel, and on the phone, a press on a file's button brings that file into view again. For a file the chat edited, or one inside an opened commit, the button lit up and the list stayed where it was. The pressed file's heading is now marked too, so a short file near the end, which cannot come to the top, is still plain to see.

A file listed in two places, as in the chat's edits and again uncommitted, or edited in two checkouts, has a button for each, and only the pressed one lights. The row of buttons scrolls sideways, so every file can be reached.
