---
raise: comments +2, crate runtime +6, tests +62
---

A child session's lease deadline is now stored on its own host instead of being stamped on the parent's host while wiring the child's plan. A live parent that has no deadline, or has time left on its own clock, can keep leasing children after a shorter-lived child finishes; a genuinely expired parent is still refused, and a child's grandchildren stay bounded by the child's lease.
