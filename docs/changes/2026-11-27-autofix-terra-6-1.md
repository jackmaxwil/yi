---
version: 0.1143.0
shares: #2408 both change scripts/pr_autofix.py; that pull request adds lines below the tier table and other selfcheck cases, this one changes the medium tier's model, and the two merge without conflict
---
The autofixer's medium tier now runs GPT-6.1 Terra at high thinking in place of 5.6 Terra, and the bundled OpenRouter catalog carries `openai/gpt-6.1-terra`.
