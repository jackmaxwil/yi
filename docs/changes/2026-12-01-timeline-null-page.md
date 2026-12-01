---
version: 0.1203.0
issue: Closes #2509
---
The bots' paged reader no longer stops on the forge's answer to a page past the last one. Forgejo's timeline route answers such a page with `null` where the other list routes answer an empty list, and the reader took anything that was not a list as a listing that failed. A pull request whose timeline held exactly one full page of 30 rows therefore stopped every merge-queue tick with `the forge did not list #N's timeline: None` until its timeline grew. After a page that listed, an empty answer now ends the listing. On the first page it still raises, so a missing pull request is never read as one with no history.
