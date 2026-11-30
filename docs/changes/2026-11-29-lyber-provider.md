---
ledger=: lyber provider | 5 | core | M | M | #2443 Lyber is a built-in provider: its models come from its chat completions API at https://api.lyber.ai/v1 with the key in LYBER_API_KEY, the catalog narrowed to the ids /v1/models returns for the key, and a schema request is sent without response_format because Lyber refuses that field
shares: #2424 both add a provider arm to crates/ai/src/refresh.rs; this adds the lyber arm only
raise: crate ai +12, crate types +2, tests +111
---
Lyber joins the built-in providers. Its API is OpenAI chat completions compatible, so it runs on the existing openai-completions path, with its catalog narrowed to the ids /v1/models returns for the key. Lyber rejects request fields it does not advertise, so the structured-output field is left out for it.

Break: a custom provider named `lyber` in `config.json` now fails to load, because `lyber` is a built-in id. Rename the custom entry to a non-built-in id and point its model references at the new name; the load error names `lyber`. Users who wrote the hand-written workaround need this edit before they upgrade.
