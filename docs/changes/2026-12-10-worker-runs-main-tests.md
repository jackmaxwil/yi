---
version: 0.1418.0
issue: Closes #2873
cut: none scripts/pr_autofix.py
raise: tests +9
---
The fixer's worker runs main's tests green again, and the box job says why a test fails there. yi-runtime's tests spawn the built `yi`, but only yi-cli's own tests are told where it is; the rest looked in the checkout's `target/`, which the worker never builds into, so three secret-store tests and the harness's home test failed there on every pull request since the secret store landed in #2688, while the gate passed them. They now find `yi` beside their own build. The daemon upgrade test put its fake host's home three directories below its scratch dir, so the sockets under that home passed the unix socket path limit under the worker's 62-byte temp dir, and under macOS's, where the daemon never bound; its scratch dir now sits under /tmp, as the console drive's already does. The box named each test that fails at main too and nothing more, so no run showed why; it now prints each one's failure row and its panic or returned `Error:` line, up to 80 rows and a note at the cut, and the fixer's own refusals show a test's returned error the same way.
