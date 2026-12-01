---
version: 0.1190.0
issue: Refs #2359
raise: crate runtime +14
cut: none crates/runtime/src/subagent/report.rs
shares: #2377 the same supervisor stack: it lands next and takes this branch's split of the missing words from their cut row
---
The brief report and the answer preview now collapse whitespace and clamp through one helper.
