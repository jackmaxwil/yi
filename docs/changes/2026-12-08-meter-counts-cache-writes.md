---
version: 0.1348.0
issue: Refs #2754
shares: #2727 it changes the fixer's daily cap, worker start and asker; this changes one pinned ledger line in a fixer case and touches none of those
cut: none scripts/bot_meter.py
---
The bots' reports left out one kind of token a model call is billed and limited by: what it writes to the provider's cache. A fixer call's `--tokens` limit counts those writes with its fresh input and its output, so pull request #2691's calls read as cut at a 64,500-token limit while their reports showed under 23,000 tokens between them. Now every bot comment's status line says "cached N, cache writes M", and its hidden ledger line carries `twrite=M`, so a report shows what the limit counted. Older comments have no such number and read as zero. No limit, price or cap changes.
