---
version: 0.1202.0
decisions: D646
ledger=: lyber provider | 5 | core | M | M | #2443 Lyber is a built-in provider with no compiled-in model list: with a key in LYBER_API_KEY or from `yi login lyber`, a `lyber/<id>` model is looked up at https://api.lyber.ai/v1/models on first use and in every model list, runs on the chat completions path, and a schema request is sent without response_format because Lyber refuses that field; with no key nothing is asked of Lyber
ledger~: custom providers | a built-in id refuses at load | a built-in id refuses at load except `lyber`, whose custom entry takes precedence
decision: Lyber's models are read from its own model list at first use, never compiled in, and a custom `lyber` provider takes precedence over the built-in one, including its models and credentials (amends D562) | the owner asked that the list be inferred dynamically, models.dev lists no Lyber models, and existing Lyber configurations must keep working after the built-in id is added | bundle a hand-kept list of Lyber models and require those users to rename their custom provider
raise: crate ai +41, crate runtime +11, crate types +1, tests +337, comments +4
---
Lyber joins the built-in providers. It has no catalog file: its models are whatever its own `/v1/models` lists for the key, discovered the way a `config.json` provider with no `models` is, so a model Lyber adds needs no release of yi. Its API is OpenAI chat completions compatible, so it runs on the existing openai-completions path. Lyber rejects request fields it does not advertise, so the structured-output field is left out for it.

With no Lyber key, a `lyber/<id>` model is refused with how to supply one, and no model list or picker sends Lyber a request.

Existing custom providers named `lyber` keep their endpoint, models and credentials. They take precedence over the built-in Lyber provider until the custom entry is removed.
