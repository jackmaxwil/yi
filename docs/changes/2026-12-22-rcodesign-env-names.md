---
version: 0.1586.0
issue: 3182
---
The nightly release no longer stops at the notary key with `UnknownField("sha256", ...)`. `rcodesign` reads every `RCODESIGN_*` environment variable as its own configuration, and `release.yml` named the tool's download `RCODESIGN_URL` and `RCODESIGN_SHA256`; they are `APPLE_CODESIGN_URL` and `APPLE_CODESIGN_SHA256` now. The step first ran with the `APPLE_*` secrets set in release run 43234, which published nothing.
