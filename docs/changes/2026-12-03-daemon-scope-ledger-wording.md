---
version: 0.1260.0
issue: Refs #2450
ledger~: yi-sdk Python package | in both twins and on a session a program creates on a daemon;; a session a program creates on a daemon takes | a session a program creates on a daemon takes
ledger~: yi-sdk Python package | in both twins and raises `NotYet` on a daemon session, and its contained shell | in both twins and on a session a program creates on a daemon, and its contained shell
---
The feature ledger's yi-sdk row says again what is true of `scope=`: it narrows a private session and a session a program creates on a daemon. Two changes that landed back to back each edited that one sentence, so the second edit no longer applied; the recorder kept its text as a stray clause at the end of the row and left the sentence saying a daemon session raises `NotYet` for `scope=`, which stopped being true with the daemon session's launch words. No code changes.
