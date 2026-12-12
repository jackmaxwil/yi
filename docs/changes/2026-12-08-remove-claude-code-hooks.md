---
version: 0.1395.0
decisions: D845
issue: Closes #2795
decision: Claude Code tool hooks leave Yi, and attaching to a daemon on another machine and placing a child there over SSH enter its scope; YI_DESIGN §1.2 lists the hooks as left and narrows the placement exclusion to a VM, a cloud, and a kernel or agent loop inside a container, and the wall table loses its `effect:hook` row with them | §1.2 lets a top-level feature in only when one leaves in the same commit, and remote attach (#2764) is the first change that puts work on another machine; asked which feature should leave, the owner answered "remove claude code hooks" | restore `crates/runtime/src/claude_hooks/`, `crates/runtime/src/permission/hooked.rs`, `crates/cli/src/mcp_hooks.rs`, their call sites, tests and fixtures from this change's parent, and put the placement clause and the hooks entry in §1.2 back as they were
ledger-: Claude Code tool hooks
ledger~: web_search (OpenRouter server search) | 7.10 | 7.9
cut: docs/YI_DESIGN.md | ### 7.9 Claude Code hooks | Claude Code tool hooks left scope when another machine entered it (§1.2, #2795)
cut: none crates/cli/src/mcp_hooks.rs
cut: none crates/cli/tests/mcp_cli.rs
cut: none crates/mcp-cli/src/lib.rs
cut: none crates/runtime/src/claude_hooks/config.rs
cut: none crates/runtime/src/claude_hooks/exec.rs
cut: none crates/runtime/src/claude_hooks/mod.rs
cut: none crates/runtime/src/claude_hooks/shape.rs
cut: none crates/runtime/src/goal/mod.rs
cut: none crates/runtime/src/permission.rs
cut: none crates/runtime/src/permission/hooked.rs
cut: none crates/runtime/src/schedule/adapter.rs
cut: none crates/runtime/src/schedule/mod.rs
cut: none crates/runtime/src/schedule/watcher.rs
cut: none crates/runtime/src/session/hooks.rs
cut: none crates/runtime/src/tools.rs
cut: none crates/runtime/src/wiring.rs
cut: none crates/runtime/tests/channel_e2e.rs
cut: none crates/runtime/tests/claude_hooks/config.rs
cut: none crates/runtime/tests/claude_hooks/edits.rs
cut: none crates/runtime/tests/claude_hooks/gates.rs
cut: none crates/runtime/tests/claude_hooks/managed.rs
cut: none crates/runtime/tests/claude_hooks/mod.rs
cut: none crates/runtime/tests/claude_hooks/outputs.rs
cut: none crates/runtime/tests/fixtures/claude_hooks/doc-pretooluse-bash.json
cut: none crates/runtime/tests/fixtures/claude_hooks/hookify-hooks.json
cut: none crates/runtime/tests/lanes.rs
cut: none crates/runtime/tests/plan_verify.rs
cut: none docs/guide/claude-code.md
cut: none docs/ledger-journeys.txt
shares: #2799 it moves the box host into the session file; this only deletes the Claude Code hook wiring in the files both touch
shares: #2793 it changes how OpenRouter hosts are chosen; this only deletes the Claude Code hook wiring in the files both touch
shares: #2782 it changes the daemon's SIGTERM path; this only deletes the Claude Code hook wiring in the files both touch
shares: #2781 it adds a prompt request id; this only deletes the Claude Code hook wiring in the files both touch
shares: #2748 it adds a microVM place broker and edits the same §1.2 placement clause; this narrows that clause for remote attach and deletes the hook wiring
shares: #2741 it adds /update and /reload; this only deletes the Claude Code hook wiring in the files both touch
shares: #2740 it adds prompt recall and queued edits; this only deletes the Claude Code hook wiring in the files both touch
shares: #2736 it changes config loading; this only deletes the Claude Code hook wiring in the files both touch
shares: #2730 it defers tool schemas in the tool adapter; this deletes the adapter's hook path beside it
shares: #2729 it finishes the compaction trigger; this only deletes the Claude Code hook wiring in the files both touch
shares: #2728 it adds the task board; this only deletes the Claude Code hook wiring in the files both touch
shares: #2726 it adds rewind turns; this only deletes the Claude Code hook wiring in the files both touch
shares: #2705 it adds session tools; this only deletes the Claude Code hook wiring in the files both touch
shares: #2688 it adds a secret store at the permission and tool seams; this deletes the hook verdicts and the mcp hook seam beside it
shares: #2660 it loads skills locally; this only deletes the Claude Code hook wiring and the hook trust source in the files both touch
---
Yi no longer runs Claude Code's `PreToolUse`, `PostToolUse` and `PostToolUseFailure` hooks. `YI_CLAUDE_HOOKS` and `YI_CLAUDE_HOOKS_FILES` are gone and setting them does nothing: tool calls, a cell's `yi mcp` call, and the shell checks of a goal, plan or schedule run under Yi's own permission modes, rules, sandbox and wall alone. The project's `.claude` directory is no longer closed to a contained command's writes, since nothing Yi runs reads hooks from it. This makes room in the one-in-one-out scope list for attaching to a daemon on another machine (#2764), which now enters it.
