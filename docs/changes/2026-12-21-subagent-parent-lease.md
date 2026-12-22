---
version: 0.1562.0
shares: #3141 both edit crates/runtime/src/wiring.rs at unrelated places; this moves a host deadline assignment into subagent_host, #3141 composes attached tools and touches its own wiring.rs lines; whichever lands second merges main
shares: #3122 both edit the deadline block in wire_plan_request and subagent host tests; this moves the parent-host deadline write out of wire_plan_request into subagent_host, #3122 adds verify_deadline and inherited-clock work beside it; whichever lands second merges main
raise: comments +2, crate runtime +6, tests +62
---

A child session's lease deadline is now stored on its own host instead of being stamped on the parent's host while wiring the child's plan. A live parent that has no deadline, or has time left on its own clock, can keep leasing children after a shorter-lived child finishes; a genuinely expired parent is still refused, and a child's grandchildren stay bounded by the child's lease.
