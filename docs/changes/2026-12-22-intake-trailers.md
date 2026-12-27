---
version: 0.1565.0
issue: Closes #3166
---
The commit check accepts the three trailers the squash GitHub intake writes, `GitHub-Head`, `Mirror-Base` and `Forge-Base`, each with a full commit id. It refused every imported commit before, so no imported pull request could pass the guardrails lane.
