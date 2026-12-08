---
version: 0.1320.0
issue: Closes #2698
cut: none scripts/pr_autofix.py
---

The fixer now accepts a pull request description edit whose section the model named with its markdown heading marker, such as `## Files edited`. Before, it looked for `## ## Files edited`, found nothing, and failed the attempt.
