---
version: 0.1547.0
ledger~: reload tool | one `reload` model tool asks the daemon to replace this project's worker with the installed `yi` binary (or upgrade the whole server when no install receipt names one) | one `reload` model tool asks the daemon to upgrade the running server onto the installed `yi` binary, regardless of the lane worktree cwd
cut: none crates/runtime/src/reload.rs
cut: none skills/yi/reload/SKILL.md
---
The reload tool no longer derives the worker root from the session's lane cwd. It upgrades the whole running server onto the installed binary, which works when the daemon serves the main worktree while the session runs in a lane. Waiting blockers return immediately and the session resumes from the ledger once idle; an already-current server reports that it is already serving the installed build. Shared daemon request code remains in `yi_runtime::reload::daemon_ask` for `yi worker replace` and the tool.
