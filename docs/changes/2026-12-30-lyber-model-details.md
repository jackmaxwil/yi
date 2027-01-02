---
version: 0.1666.0
issue: 3332
cut: none crates/types/src/config.rs
shares: #3284 this branch adds one module line to crates/types/src/lib.rs
raise: crate types +57, crate ai +6, tests +76
ledger~: lyber provider | on first use and in every model list | on first use and in every model list, taking each model's output cap, image input, efforts and prices from Lyber's nested details
---
A Lyber model now has the limits Lyber publishes for it. Yi read only the common fields of Lyber's model list, so every Lyber model had an output cap equal to its context window, took text only and offered no thinking levels. The nested `lyber` object now supplies the output cap, image input and reasoning efforts with their aliases, and `billing` supplies prices, converted from micro-USDC to dollars per million tokens. `lyber.default_output_tokens` and `lyber.thinking_token_budget_max` are not read: Yi asks for at most 32768 output tokens and sends no thinking budget on this path.

A model on the OpenAI chat completions path whose level map names a value for `off` now sends it, so turning thinking off on a Lyber model says `none` instead of leaving Lyber's default in force.
