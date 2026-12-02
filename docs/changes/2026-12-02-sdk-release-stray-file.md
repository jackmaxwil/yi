---
version: 0.1220.0
issue: Refs #2470
---
The SDK's release uploads the wheel and the sdist and nothing else. `uv build` also writes a `.gitignore` into its output directory, and the upload posted every file it found there: the second tagged run of `yi-sdk-v0.1.0` built both files and then died reading `.gitignore` as an archive (`tarfile.ReadError: file could not be opened successfully`), before anything was sent. The selfcheck's stand-in build now leaves that `.gitignore` beside its files, as the real build does; with the old upload it fails with the forge job's own error.
