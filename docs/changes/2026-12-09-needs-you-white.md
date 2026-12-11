---
version: 0.1410.0
issue: Closes #2832
---
Desktop draws a session that waits on the person in white, not teal: the `needs_you` colour is `#ffffff` in the token table and in Yi Dark. The mockup still draws teal, so the built-in theme test maps Yi Dark's `needs_you` to white on purpose; the other four built-in themes keep their own values. Sorting waits-on-you first in the thread list waits on #2828.
