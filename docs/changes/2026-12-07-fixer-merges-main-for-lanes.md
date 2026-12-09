---
version: 0.1330.0
issue: Closes #2722
cut: none scripts/pr_autofix.py
cut: none scripts/pr_autofix_cases.py
---
When a pull request is behind main and a lane other than the tests is red, the fixer now merges main in a scratch worktree and reruns that lane before it pays a model. If the merge turns the lane green, the fixer merges main into the branch instead. Before, this trial covered failing tests only. #2697's guardrails lane failed on serde_json advisories that main had already fixed, and two models were paid to bump the lockfile again; both missed after more than forty-five minutes. The trial stops at the attempt's end, and a lane that stays red after the merge still goes to the model.
