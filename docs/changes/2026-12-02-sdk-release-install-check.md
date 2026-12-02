---
issue: Refs #2470
---
The SDK's release job ends by fetching the version it published back from the forge's index and installing it in a clean environment, and the same check runs alone when the workflow is started by hand. `yi-sdk` 0.1.0 was published on 2026-12-02 and nothing had read it back: the release printed two accepted uploads and stopped. The check reads the index's page for `yi-sdk`, fetches the wheel by the index's own file route, refuses a file whose sha256 is not the one the page states, installs it into a fresh environment with no index, and compares the version the installed package reports with pyproject's. It fetches the file by route because the page's links name the forge's public address, which a runner may not reach or trust.

The install section of `docs/sdk.md` is corrected: an install needs an environment to install into, and `SSL_CERT_FILE` naming the forge's certificate authority; the command as written before failed twice over.
