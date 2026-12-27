---
version: 0.1627.0
shares: #3272 it adds tests elsewhere in the file; this changes one filter and one wait
shares: #3141 it adds tests elsewhere in the file; this changes one filter and one wait
raise: tests +1
---
A test of what a client may subscribe to no longer fails when a mailbox is being saved. It compared the channels folder before and after some refused calls, and counted the temporary file a save goes through as a change.

A test that a client plan's retries are counted no longer fails on a slow machine. It read the plan after the attempts had failed and before the engine had retried them all.
