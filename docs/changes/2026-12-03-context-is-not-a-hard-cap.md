---
raise: crate runtime +8
raise: tests +7
shares: #2604 it edits the hook code and appends tests in the same files, a different region from the context line
cut: crates/runtime/src/prompts/doctrine.md | window, spill bulk state to files or kernel variables before it compacts; | read as an instruction to avoid compaction, which taught the model the window is a hard cap
---
The model no longer treats the context window as a hard cap. The doctrine's Context section now says Yi compacts on its own near the window and that reads and checks are never cut to save room. The environment block's context line now reads `67K of 1.0M used (auto-compacts near the limit)`, so the meter shows its own safety net.
