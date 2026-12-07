---
issue: Closes #2735
cut: none scripts/pr_autofix.py
cut: none scripts/pr_autofix_cases.py
---
A fixer that runs out of time no longer throws away work it has paid for. The worker was told one time as the moment its model turns stop, and the host killed it 60 seconds after that same time, while a fix still had its commit hook to run: 16 fixes in two days died inside their own commit, about $29 of model turns with nothing pushed, and each retry began from nothing. Now an attempt's 45 minutes only stop new model turns, and the worker is killed at the pass's own end. A findings fix, which answers its findings three at a time, also leaves each batch the commit hook has passed as a ready commit; if the worker is killed, the host pushes that commit and says which findings wait for the next round. A batch the hook refused is never pushed this way. Each commit hook's verdict is written to the worker's log, so a slow fix says where its time went.
