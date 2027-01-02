---
name: local-inference
description: >
  Local inference engines (splash, llama-cpp, mlx): install, start, stop and
  remove a model server on this Mac and pick its models as `<engine>/<id>`. Use
  when a person wants a model run locally, a local model fails to start, or a
  local session is slow across turns. Do NOT use for hosted providers or a
  custom provider the person runs themselves (that is providers in config.json).
covers: plugin:splash, plugin:llama-cpp, plugin:mlx
match_phrases: |
  ask: local inference | local inference engine | run model locally
  ask: run local model | install llama cpp | start llama cpp | llama cpp
  ask: install mlx engine | start mlx server | mlx model server
  ask: local model fails | local model not starting | local model slow
  ask: stop local model | remove local engine | use model on this mac
  ask: splash engine | offline model
near_miss: |
  Set the default model to sonnet high.
  Is the local time shown in the footer?
  Which hosted model is cheapest?
  Run the server on this port.
---

# Local inference

Usage: `yi local [status [--json]] | install <engine> | start <engine> [model] | stop <engine> |
remove <engine> | model <engine> <model> | log <engine>`. The same words follow `/local` in a
session. `status --json` prints one object per engine: `engine`, `version`, `state` (`not
installed`, `stopped`, `starting`, `serving`, `serving (not started by yi)`, `unsupported`),
`pid`, `port`, `model`, `served`, `provider`.

Each engine is its own plugin and its own provider, on its own loopback port:

| Engine | Port | Wire | Takes | Pick it for |
| --- | --- | --- | --- | --- |
| `splash` | 8740 | Anthropic messages | `owner/repo[:variant]`, a GGUF or MLX repo | its six families and their fine-tunes (Inkling, Qwen3.x, Flint): DFlash2 drafts and a prefix cache that resumes past each reply |
| `llama-cpp` | 8741 | chat completions | `owner/repo[:quant]` (a GGUF repo) or a `.gguf` path | any GGUF architecture llama.cpp knows |
| `mlx` | 8742 | chat completions | an MLX repo (`mlx-community/...`) or a folder | MLX checkpoints |

Config lives in `local` in `~/.yi/config.json`: `autoStart` (on unless false) and one block per
engine (`splash`, `llamaCpp`, `mlx`) with `model`, `port` and `args`, extra engine flags placed
after Yi's own. `start` writes `model` and `port` there, so the next start needs no model.

## How the pieces combine

- Picking `splash/<id>` (or `llama-cpp/…`, `mlx/…`) in a session starts that engine on that model
  when nothing serves it. The session keeps its model and moves once the engine answers. The first
  start downloads the model into the engine's Hugging Face cache; Inkling's Q4_K_M is 18 GB, so the first answer waits on the download.
- One engine serves one model. Starting it on another model stops the first.
- Yi's own flags are the agent defaults: Splash keeps its weights loaded and its cache across
  restarts (`--idle-release off --persistent-cache`), llama.cpp offloads every layer and reuses
  cached prefixes (`-ngl 999 --cache-reuse 256 --jinja`).
- The settings page has a Local tab, in the console and in the desktop app: one row per engine
  with install, start or stop, and remove.

## Recovering

- `exited before serving`: the error carries the end of `~/.yi/local/<engine>.log`. An unknown
  architecture means this engine cannot load the model: try another engine.
- `still starting after N s`: the download or the load is still running. `yi local log <engine>`
  shows its progress; `yi local status` says `serving` when it lists the model.
- `remove` deletes the engine, never the downloaded models: they stay in `~/.cache/huggingface`.
- A provider of the same id in `providers` wins over the engine's own, so a person's remote
  llama-server under `llama-cpp` keeps working.
