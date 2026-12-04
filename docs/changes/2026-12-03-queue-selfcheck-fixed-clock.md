---
version: 0.1264.0
issue: Refs #2546
cut: none scripts/queue_program.py
cut: none scripts/pr_queue.py
shares: #2621 main's gates go red at random until this lands, and #2621 waits on the forge; the two touch different selfcheck cases
---
The queue program's selfcheck no longer fails at random on main's gates. Its rows differential runs each recorded moment through the live tick and then through the program and compares their writes; the `yi/state` status both write names each pull request's age in hours, and each half read the real clock on its own. A run in which some pull request's age crossed a whole hour between the two halves wrote `296 h` on one side and `297 h` on the other and failed, which turned two unrelated pull requests red within an hour ("a raced label", "a parent closed unmerged"). With some two hundred distinct recorded minutes, an hour boundary falls every seventeen seconds or so, so a run lasting a few seconds on a loaded runner hit one often.

Both halves now read one fixed clock: the rows cases run on 2026-12-03T00:00Z, after every recorded moment, and each scenario tick reads the clock once and hands that one value to both halves. A new selfcheck case steps the clock an hour before each half and requires the rows writes to stay equal. `pr_queue`'s report, tick, parked and heartbeat cases now run on its fixed `OFF_NOW` as well.

The `database is locked` text seen in a local failure is the answer a stand-in forge gives in the fixtures, not a real database. The live shadow comparison on the forge does not have this fault: it already labels a difference only in an age as `explained: clock`.
