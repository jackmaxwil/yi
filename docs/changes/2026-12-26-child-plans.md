---
version: 0.1630.0
decisions: D954
issue: Closes #3257
growth: +66 a failed todo's second try reuses the ended child through the one rebuild path; nothing old was left to delete
raise: tests +165, comments +3, crate runtime +60
decision: A plan's second attempt at a todo goes to the child that made the first | the child has read the code and holds its own checkout, while a new one was told only that the last had failed and began again; the third attempt is still a new child, so one that is stuck does not keep the todo | briefing a new child on every attempt again
---
A plan's retry goes back to the child that failed.

When a delegated todo failed its check and was retried, Yi briefed a new child under the same
name. It was told the last attempt had failed and why, and read everything again. Now the second
attempt is the next turn of the child that made the first: it gets the brief, what its work failed
on, and its own checkout, brought up to the repository as it is now.

A third attempt is a new child's. So is an attempt after the child's spawn settings changed, such
as its model, isolation, wall or check command, or after the provider refused the request itself,
which the same transcript would only repeat. A worker given other context or another stated
criterion stays the same child and reads both in its new brief. When the child cannot be built
again, a new one gets the todo and the parent is told why.
