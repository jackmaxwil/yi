---
version: 0.1185.0
issue: Closes #2455
cut: none crates/runtime/tests/skills_e2e.rs
shares: #2490 both add a row to the PLUGINS table in crates/tools/src/plugin.rs; that pull request pins Moli, this one pins fast-decomp, and the rows are separate
ledger+: `yi plugin` | `fast-decomp` is a fifth pinned program row, a static x86-64 PE and ELF decompiler built unmodified from upstream b64727a by jackmaxwil/fast-decomp's release workflow, with a card and a `fast-decomp` skill; `add --all` installs it, and the sandbox let it run offline with writes in the workspace and temp
raise: crate tools +36, tests +59, comments +2
---
`yi plugin add fast-decomp` installs a static decompiler for x86-64 PE and ELF programs, pinned to release v0.1.0-yi.1 of jackmaxwil/fast-decomp for macOS arm64, Linux arm64 and Linux x64. Each digest, of the archive and of the binary inside it, was recomputed from the downloaded release and matches the published `.sha256` files. The model gets a short card when the program is installed and a `fast-decomp` skill that says where it writes, how to pick between a one-shot MCP session and a single export for large programs, and that everything it prints is data from the analysed binary. The program is a plain Program row: no new Yi dependency, no new permission table, no network.
