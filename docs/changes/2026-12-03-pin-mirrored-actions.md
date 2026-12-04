---
issue: Closes #2648
cut: none .forgejo/workflows/postmerge.yml
cut: none .forgejo/workflows/pr.yml
cut: none docs/FORGE.md
---
Every mirrored `uses:` step in the forge workflows names its `the image registry` copy by the full commit SHA its tag pointed at on 2026-12-03 (`actions-checkout` v4, `actions-cache` v4, `actions-upload-artifact` v3, `actions-download-artifact` v3, `swatinem-rust-cache` v2), and the mirrors' sync is off, so a tag moved upstream no longer changes what a job runs. The zizmor `unpinned-uses` and `artipacked` ignores those lines carried are gone: with the SHA named, zizmor 1.31.1 reports no finding on any workflow.
