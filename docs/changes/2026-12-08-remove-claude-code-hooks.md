---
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
---
Yi no longer runs Claude Code's `PreToolUse`, `PostToolUse` and `PostToolUseFailure` hooks. `YI_CLAUDE_HOOKS` and `YI_CLAUDE_HOOKS_FILES` are gone and setting them does nothing: tool calls, a cell's `yi mcp` call, and the shell checks of a goal, plan or schedule run under Yi's own permission modes, rules, sandbox and wall alone. The project's `.claude` directory is no longer closed to a contained command's writes, since nothing Yi runs reads hooks from it. This makes room in the one-in-one-out scope list for attaching to a daemon on another machine (#2764), which now enters it.
