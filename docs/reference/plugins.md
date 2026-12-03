# Plugins

Rendered from `crates/tools/src/plugin.rs`, `crates/permission/src/lib.rs` by `python3 scripts/guardrails/check_docs_reference.py --write`. Edit the source, then run it.

A plugin is an outside program Yi downloads, checks against a pinned sha256 and keeps in `~/.yi/plugins/<name>/<version>/`. `yi plugin add <name>` installs one, `yi plugin add --all` every one marked `--all`, and `yi plugin list` shows what is installed.

| plugin | version | what it gives you | installed by |
|---|---|---|---|
| `ripwire` | 0.6.5 | a code map: an edit's broken callers, a symbol's callers, the code a task touches | `--all` |
| `fast-decomp` | 0.1.0 | a static decompiler: x86-64 PE and ELF programs to C-like text, one function at a time | `--all` |
| `chrome` | 155.0.8059.39 | Chrome for Testing's headless shell (~100 MB), which the console's browser pane runs when no Chrome or Chromium is installed | `--all` |
| `agent-desktop` | 1.0.2 | operates any Mac app through its accessibility tree, asking once per app | by name: it acts on this machine |
| `agent-browser` | 0.41.0 | drives a headless Chrome held in a sandbox: this Mac's apps unasked, the internet after one yes per session | by name: it acts on this machine |
| `splash` | 1.7.4 | Splash, a Metal inference engine with DFlash2 drafts and a prefix cache across turns, served by `yi local start splash` | by name, or `yi local install` |
| `llama-cpp` | b12856 | llama.cpp's llama-server, any GGUF on Metal, served by `yi local start llama-cpp` | by name, or `yi local install` |
| `mlx` | 0.32.2 | mlx-lm's server, MLX checkpoints on Apple silicon, in a hash-locked venv, served by `yi local start mlx` | by name, or `yi local install` |
