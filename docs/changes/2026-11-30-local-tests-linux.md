---
issue: Closes #2491
raise: crate runtime +11, comments +1
---
The llama.cpp engine tests run only where llama.cpp pins a build. It pins only macOS arm64, so on the Linux test runner `Plugin::program` has no path and the tests' fake llama-server had nowhere to sit: since the local engines landed, every test lane failed with `no pinned path`. The fake-server helper now says whether this platform has a pinned path, read from the plugin table, and the llama.cpp parts of four tests return early when it has none; the Splash and unknown-engine assertions still run on every platform.
