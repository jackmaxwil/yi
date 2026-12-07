---
version: 0.1283.0
issue: Closes #2527
---
Two slow tests that only the post-merge lane runs read what the waits work changed, and main's post-merge check has been red since it landed. A terminal drive test waited for the words "still running", which a backgrounded command's wait card no longer draws; it now waits for the card's own row, "became a job". A test that asks the host and a notebook cell for the same watcher compared the time each one's probe saw a change; that time is each caller's own, like the other clock fields the comparison already sets aside.
