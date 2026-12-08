# Sign in

```bash
yi login --list              # the providers you can sign in to
yi login <provider>          # store a key or sign in through the browser
yi logout <provider>
```

Keys and tokens are saved under `~/.yi/providers/tokens/` (mode 0600), never in the config. An
`*_API_KEY` environment variable wins over a saved key.

## By how you pay

| you pay with | provider | sign in |
|---|---|---|
| an API key | `openrouter`, `openai`, `anthropic`, `google`, `lyber` | `yi login <name>` and paste the key, or pipe it on stdin |
| a Claude Pro or Max subscription | `claude` | `yi login claude`, then paste the `code#state` the page shows |
| a ChatGPT Plus or Pro subscription | `openai-codex` | `yi login openai-codex` |
| a Google account (Gemini 4) | `antigravity` | `yi login antigravity` |
| a Cursor account | `cursor` | `yi login cursor`; `--no-browser` skips opening it |
| your own server | any OpenAI or Anthropic compatible endpoint | `providers` in config, below |
| this Mac | `splash`, `llama-cpp`, `mlx` | [Run models locally](../guide/local-models.md) |

- **Claude.** The subscription is stored as `anthropic`, so `anthropic/...` models use it. A stored
  API key and a subscription share that slot, and the last login wins.
- **Gemini 4.** `antigravity/gemini-4-*` runs on the account's subscription quota; `google/gemini-4-*`
  runs on an AI Studio key and is billed per token. `/quota` shows a subscription's windows.
- **Lyber.** Its models are whatever its `/v1/models` lists for your key, found on first use.
- **Kimi.** Copy [the OAuth profile template](../examples/oauth-profile.json) to `~/.yi/oauth/kimi.json`
  and run `yi login kimi`.

## Your own server

A provider under `providers` in `~/.yi/config.json` is addressed `<id>/<model>`:

```json
{
  "providers": {
    "mygw": {
      "baseUrl": "https://gateway.example.com/v1",
      "api": "openai-completions",
      "apiKeyEnv": "MYGW_API_KEY"
    }
  }
}
```

- **`api`** is `openai-completions` (the default), `openai-responses` or `anthropic-messages`.
  The key is sent as a bearer token on each.
- **`models`** may be left out: Yi reads the server's `/models` on first use, with each model's
  context, output limit and reasoning levels when the server lists them.
- **Baseten.** A deployment is OpenAI compatible; the `baseten` skill has its entry.

## Check it

```bash
yi --model mygw/some-model "say hi"
yi doctor
```

A model call with no credential fails naming the command to run, such as `run: yi login openai`.
