# Run models locally

On an Apple-silicon Mac, Yi installs an inference engine, serves a model on a loopback port, and
treats the engine as a provider of its own name.

```bash
yi local install splash
yi local start splash nokeepai/Inkling-2-Mini-Unbound-GGUF:v3.1-Q4_K_M
yi local status
yi local stop splash
```

Then pick `splash/<model>` in `/model`. The same words follow `/local` in a session, and the
settings page has a Local tab with install, start, stop and remove for each engine.

## The engines

| engine | port | takes | pick it for |
|---|---|---|---|
| `splash` | 8740 | `owner/repo[:variant]`, a GGUF or MLX repo | its families and their fine-tunes (Inkling, Qwen3.x, Flint), with draft decoding and a prefix cache that resumes past each reply |
| `llama-cpp` | 8741 | `owner/repo[:quant]` (a GGUF repo) or a `.gguf` path | any GGUF architecture llama.cpp knows |
| `mlx` | 8742 | an MLX repo (`mlx-community/...`) or a folder | MLX checkpoints |

## How it behaves

- **Start on pick.** Picking a local model starts its engine when nothing serves it
  (`local.autoStart`, on unless false). The first start downloads the model into the Hugging Face
  cache, so it can wait on many gigabytes.
- **One model each.** Starting an engine on another model stops the first.
- **Remembered.** `start` writes `model` and `port` under `local.<engine>` in the config, so the
  next start needs no model. `args` there adds engine flags after Yi's own.
- **Removing.** `yi local remove <engine>` deletes the engine, never the downloaded models; they stay
  in `~/.cache/huggingface`.

## When it fails

- `exited before serving`: the error carries the end of `~/.yi/local/<engine>.log`. An unknown
  architecture means this engine cannot load the model: try another engine.
- `still starting after N s`: the download or the load is still running. `yi local log <engine>`
  shows its progress, and `yi local status` says `serving` once it lists the model.
- A provider of the same id in `providers` wins over the engine's own, so a remote llama-server you
  name `llama-cpp` keeps working.
