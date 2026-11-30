---
version: 0.1142.0
issue: Closes #2425
raise: tests +7
---
Session titles work again on Claude models that cannot turn thinking off, such as Haiku 5.5. Wherever Yi would have sent the effort `minimal`, which the API refuses, it now sends `low`; this also covers the other calls that ask for thinking off, such as compaction.
