---
version: 0.1298.0
issue: Closes #2648
shares: #2635 it adds a job-start step and shadow steps to autofix.yml, in lines this branch does not touch; this changes only the checkout line
---
The checkout steps of autofix.yml, queue.yml and review.yml, the three mirrored `uses:` lines #2651 left on `actions-checkout@v4` while #2653 rewrote them, now name the commit that tag points at (`11d5960a326750d5838078e36cf38b85af677262`), and their zizmor `unpinned-uses` ignores are gone. Every `uses:` step in the forge workflows is now pinned to a commit.
