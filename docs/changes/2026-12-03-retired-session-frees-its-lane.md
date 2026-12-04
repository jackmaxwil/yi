---
version: 0.1299.0
issue: 2613
shares: #2607 edits hooks.rs near line 236 and this adds three lines to retire near line 655, different hunks
shares: #2601 edits lanes.rs near line 4141 and this adds a test near line 257, different hunks
raise: crate runtime +3, tests +34
---
A session the worker evicts or closes now hands its lane back, so the same session resumes into it. Before, the retired session's lane stayed claimed by the still-running worker process, and the resume took a second slot and failed with `'yi/<session>' is already used by worktree at …/<slot>`. `AgentSession::retire` releases the lane the way a quit does: a clean tree frees the slot, a tree with uncommitted work stays on its branch as the session's own slot, which the next claim of that session takes back.
