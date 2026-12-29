---
version: 0.1650.0
issue: Closes #3313
cut: none scripts/merge_baseline.py
---
A pull request that removes a stored shape can land through the merge queue again. When the queue
combined it with a main that had changed the same record, the removed entry came back from main's
copy and the check failed on every try. An entry one side removed and the other left alone now
stays removed; one the other side changed is kept.
