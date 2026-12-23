---
version: 0.1589.0
issue: 3181
shares: #2823 both edit the asset upload loop in scripts/mirror/publish.sh; this one changes only the upload URL and adds a comment
---
The public GitHub releases page no longer shows "unknown" in Linux asset names. `scripts/mirror/publish.sh` gives each asset it uploads a display label with the target triple's vendor field removed. The file names and download URLs keep the full triple, because `yi update` and `scripts/install.sh` ask for them. The 84 assets already published were relabeled by hand on 2026-12-22.
