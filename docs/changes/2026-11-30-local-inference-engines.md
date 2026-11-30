---
version: 0.1161.0
decisions: D629
issue: Closes #2472
raise: tests +215, comments +54, crate acp +21, crate cli +38, crate console +229, crate kernel +97, crate runtime +864, crate tools +63, crate tui +4, crate types +62
growth: +1350 three engine plugins, the shared `local` module, and its CLI, slash, console and desktop surfaces; weighed for deletion: a combined engine plugin (refused by the owner), a separate model registry (the engines resolve repos themselves)
decision: Yi starts and stops local inference engines as loopback servers it records under ~/.yi/local, each engine a plugin and a provider of its own name | the owner asked for one-click install, start, stop and remove of Splash, llama.cpp and MLX, and for Inkling-2-Mini-Unbound | reversible via removing the three plugin rows and the local module
ledger=: local inference engines | 17.1 | core | M | M | splash, llama-cpp and mlx plugins, each its own provider on a loopback port, installed, started, stopped and removed by `yi local`, `/local` and the settings Local tab, and started on demand when a session picks one of their models
---
Local inference. Three new plugins, `splash`, `llama-cpp` and `mlx`, each install an inference
engine (`yi local install <engine>`, or `yi plugin add`), and `yi local start <engine> <model>`
serves a model on a loopback port. The engine is then a provider of the same name, so
`splash/nokeepai/Inkling-2-Mini-Unbound-GGUF:v3.1-Q4_K_M` is pickable like any model, and
picking one when nothing serves it starts the engine on that model (`local.autoStart`). `/local`
runs the same verbs in a session, and the settings page has a Local tab in the console and in
the desktop app with install, start or stop, and remove on each engine.

Splash speaks Anthropic messages, where its cache resumes past each reply: a three-turn tool
session through Yi read 84 to 93 percent of each prompt from cache. Tree plugins now install from
tar.gz releases too (pax long names, in-tree links), custom providers on Anthropic messages list
their models at `/v1/models`, and a discovered model's window is read from `context_length` or
`max_model_len` as well.
