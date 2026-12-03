---
raise: crate runtime +8
raise: tests +7
---
The model no longer treats the context window as a hard cap. The doctrine's Context section now says Yi compacts on its own near the window and that reads and checks are never cut to save room. The environment block's context line now reads `67K of 1.0M used (auto-compacts near the limit)`, so the meter shows its own safety net.
