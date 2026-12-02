---
version: 0.1229.0
issue: Closes #2470
cut: scripts/sdk_release.py | "false": "the job's own token (the SDK_PACKAGES_TOKEN secret is empty or not passed to this job)" | the release sends the secret alone now: this forge refuses the job's own token for packages, so there is no second token to tell apart
---
`yi-sdk` 0.1.0 is released: on 2026-12-02 the tagged run uploaded the wheel and the sdist to the forge's index, and the release job's own check then fetched 0.1.0 back from the index, installed it in a clean environment and read `0.1.0` from it. The release job now sends the `SDK_PACKAGES_TOKEN` secret and nothing else. Its fallback to the job's own token is gone: this forge refuses that token for packages, which the first tagged run showed, so the fallback could only turn a missing secret into a confusing refusal. With the secret empty the job now stops before building and says so.
