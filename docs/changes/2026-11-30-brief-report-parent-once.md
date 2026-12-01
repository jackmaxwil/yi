---
version: 0.1186.0
issue: Refs #2355
raise: crate runtime +74, tests +72
cut: none crates/runtime/src/subagent/report.rs
shares: #2375 the same supervisor stack: it lands after this one and splits the missing words from their cut row in this file
shares: #2377 the same supervisor stack: it lands last and adds the warning line beside this file's report
---
A family's brief reports now read each entry of the parent's transcript once: the record of what the parent held is kept on the host and grows as later children finish, and the walk stops at the first reply after the child's spawn. A read the parent made after a child was spawned is never called held for that child, even when a later child's report already took it in.
