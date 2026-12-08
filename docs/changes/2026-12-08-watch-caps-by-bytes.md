---
issue: Refs #2676
raise: crate console +68, tests +54, comments +1
---
A watch pane no longer grows without bound on output with no line break (progress redrawn with a carriage return): past one MiB the head is let go and counted in the cut notice. A linked picture over 16 MiB is no longer read whole into the console. A test now proves the `console.autoWatch` setting row turns the watch on.
