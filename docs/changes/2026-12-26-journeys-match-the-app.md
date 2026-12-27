---
version: 0.1618.0
issue: Closes #3273
shares: #3271 it adds a debugger journey, a `project` seed in daily/run.py and drops one sentence of code.json's `about`; this moves the shared waits in daily/run.py and rewrites code.json's steps
cut: none desktop/tests/journeys/all/run.py
cut: none desktop/tests/journeys/daily/run.py
---
Yi Desktop's end-to-end journeys run again. They had fallen behind deliberate changes in the app: its headless flags need the `tooling` feature, a blank conversation is not listed, no panel opens by itself, quitting refuses a waiting approval, and Assets and VMs are gone. No app code changes.

A journey can now kill the app at a mark in its script, and its server is stopped and started when the script comes to a mark. It used to stop two seconds after the app connected, which on a busy Mac was before the chat was drawn.
