---
version: 0.1555.0
issue: none
---

Adds `scripts/ghostty_shot.py`, a reusable macOS helper that opens a command in a real Ghostty window and screenshots it. It launches `/Applications/Ghostty.app/Contents/MacOS/ghostty` directly rather than through `open -na`, because a LaunchServices-started instance leaves its `/usr/bin/login` child spinning at 100% CPU and renders a blank window. The helper finds the window by title through CoreGraphics and captures it with `screencapture -l`, so the PNG is the grid Ghostty actually painted, including kitty images and true colour.
