---
version: 0.1282.0
issue: Refs #2648
cut: none .forgejo/workflows/postmerge.yml
cut: none .forgejo/workflows/pr.yml
cut: none docs/FORGE.md
shares: #2636 it rewrites the checkout line in autofix.yml, queue.yml and review.yml, so those three stay on the tag here and are pinned after it lands; this branch changes only other lines of autofix.yml and review.yml
shares: #2635 it adds steps to autofix.yml and box.yml and a FORGE.md section on the queue shadow, in lines this branch does not touch
shares: #2363 it adds signing steps to release.yml, a different region from the checkout line pinned here
---
Every mirrored `uses:` step in the forge workflows, except the checkout steps of autofix.yml, queue.yml and review.yml (rewritten by #2636 and pinned after it lands), names its `the image registry` copy by the full commit SHA its tag pointed at on 2026-12-03 (`actions-checkout` v4, `actions-cache` v4, `actions-upload-artifact` v3, `actions-download-artifact` v3, `swatinem-rust-cache` v2), and the mirrors' sync is off, so a tag moved upstream no longer changes what a job runs. The zizmor `unpinned-uses` and `artipacked` ignores those lines carried are gone: with the SHA named, zizmor 1.31.1 reports no finding on any workflow.
