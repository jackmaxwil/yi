---
version: 0.1281.0
issue: Closes #2649
raise: crate console +30
raise: tests +29
---
A new split pane grows in from a thin sliver. The split animation started the existing pane at 12% width, so a notebook or diff pane opened at 88% of the window and shrank to its share; it now starts at 88% for the existing pane and the new pane grows to its share.
