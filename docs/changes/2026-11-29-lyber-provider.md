---
ledger=: lyber provider | 5 | core | M | M | #2443 Lyber is a built-in provider: its models come from its chat completions API at https://api.lyber.ai/v1 with the key in LYBER_API_KEY, the catalog narrowed to the ids /v1/models returns for the key, and a schema request is sent without response_format because Lyber refuses that field
ledger~: custom providers | a built-in id refuses at load | a built-in id refuses at load except `lyber`, whose custom entry takes precedence
shares: #2424 both add a provider arm to crates/ai/src/refresh.rs; this adds the lyber arm only
decision: a custom `lyber` provider takes precedence over the built-in provider, including its models and credentials (amends D562) | existing Lyber configurations must keep working after the built-in id is added | remove the Lyber exception and require those users to rename their custom provider
raise: crate ai +53, crate cli +4, crate types +2, tests +310, comments +2
---
Lyber joins the built-in providers. Its API is OpenAI chat completions compatible, so it runs on the existing openai-completions path, with its catalog narrowed to the ids /v1/models returns for the key. Lyber rejects request fields it does not advertise, so the structured-output field is left out for it.

Existing custom providers named `lyber` keep their endpoint, models and credentials. They take precedence over the built-in Lyber provider until the custom entry is removed.
