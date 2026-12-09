---
version: 0.1349.0
issue: Refs #2754
shares: #2727 it changes the fixer's daily cap, worker start and asker; this adds one alarm for a spent provider key and touches none of those
cut: none scripts/pr_autofix.py
---
On 2026-12-08 a fixer attempt on pull request #2728 met the model provider's refusal for a key past its $1,000 spending limit, and the fixer counted it as a miss, which would have stepped up a tier and in the end labelled every open pull request `autofix:failed`. A model call refused for a spent key or an account out of credits is now read as deferred, like a busy provider: the attempt posts its row with what it cost, sets no failed label and counts no miss. The attempt that meets it opens one alarm issue, "The model provider refuses the bots' key", which quotes the provider's reset time and the provider's words with their links cut, and stops the pass so its other pull requests are not each sent to the provider. While that issue is open, a pass pays for no fix; a person raises the key's limit or waits for the reset, then closes it.
