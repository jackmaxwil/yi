---
version: 0.1280.0
issue: Closes #2645
raise: crate runtime +3
raise: tests +16
cut: crates/runtime/src/prompts/doctrine.md | window, spill bulk state to files or kernel variables before it compacts; | read as an instruction to avoid compaction, which taught the model the window is a hard cap
---
The model no longer treats the context window as a hard cap. The doctrine's Context section now says Yi compacts on its own before the window fills and that reads and checks are never cut to save room. The environment block's context line now reads `67K of 1.0M used (auto-compacts, not a hard cap)`, so the meter shows its own safety net.
