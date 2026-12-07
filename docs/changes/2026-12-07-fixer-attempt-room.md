---
version: 0.1329.0
issue: Closes #2718
cut: none scripts/pr_autofix.py
cut: none scripts/pr_autofix_cases.py
---
A fixer pass starts another attempt only when the attempt's whole forty-five minutes still fit before the pass ends. The old bar was one fix turn and one repair, about thirty-two minutes, while pushed fixes took up to forty-six. The pass's end killed attempts on #2705 and #2692 after their model time was paid. The worker now writes a line as each model turn and each commit-hook run starts, so a worker killed past its time names the step it was on, where its notice used to read "(none)".
