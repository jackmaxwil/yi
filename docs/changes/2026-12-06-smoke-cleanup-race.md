---
version: 0.1323.0
issue: Closes #2704
cut: none scripts/smoke.sh
---
The nightly release's package step failed three times (2026-11-17, 2026-12-04, 2026-12-05) after `smoke: ok`: removing the throwaway HOME raced a lane process still writing into it, and the failing cleanup replaced the smoke's exit status. The cleanup now retries five times a second apart and, if the directory still will not go, says so and leaves the smoke's own verdict as the exit status.
