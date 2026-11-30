---
issue: Refs #2355
raise: crate runtime +74, tests +72
---
A family's brief reports now read each entry of the parent's transcript once: the record of what the parent held is kept on the host and grows as later children finish, and the walk stops at the first reply after the child's spawn. A read the parent made after a child was spawned is never called held for that child, even when a later child's report already took it in.
