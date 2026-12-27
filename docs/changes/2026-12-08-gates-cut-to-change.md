---
version: 0.1360.0
issue: Closes #2812
shares: #2780 it adds an arm64 Linux release lane; this adds sccache to the runner tool list and slots to heavy recipes, different lines
shares: #2660 it names the selfcheck temp files in forge_pr; this only skips the Linux clippy when no Rust changed
shares: #2809 it adds a yi-host recipe to the justfile; this adds slots to the heavy recipes and a precommit split, different recipes
shares: #2808 it adds a remote-measure recipe to the justfile; this adds slots to the heavy recipes and a precommit split, different recipes
shares: #2363 it changes other guardrail checks; this only widens the bot-selfcheck skip to the commit hook and registers one selfcheck
cut: none justfile
cut: none scripts/forge_pr.py
cut: none scripts/guardrails/check_guardrails.sh
cut: none docs/FORGE.md
---
On 2026-12-08 the Mac ran at load 300 on 16 cores and a two-second commit check took 24 minutes. The commit hook now skips the bot programs' selfchecks when the branch changes no script, workflow or kit, as the forge's pull-request rule already did, and skips fmt and clippy when it changes no Rust; `just push` skips its Linux clippy on the same rule. Heavy runs (`just check`, `test`, `journeys`, `guardrails`, `push`) each hold one of a machine-wide count of slots, a quarter of the cores unless `GATE_SLOTS` says otherwise, and wait with one line when all are held; a slot is a lock the kernel frees on exit, so a killed run never leaves one held. Rustc goes through sccache with one cache per machine, installed by Homebrew on first use, so a new worktree reuses the third-party crates another already compiled; a CI job uses it only when its runner names a persistent `SCCACHE_DIR`.
