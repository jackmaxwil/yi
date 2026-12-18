---
raise: crate oauth +108, tests +34
cut: none crates/oauth/tests/common/mod.rs
shares: #3069 another change to crates/oauth/src/flow.rs in a separate function; this one decodes the token response body
shares: #3122 edits other rows of docs/YI_DESIGN.md; this one edits the miniz_oxide row in §18.3
shares: #3117 edits other rows of docs/YI_DESIGN.md; this one edits the miniz_oxide row in §18.3
---
---
`yi login openai-codex` parsed a gzip-compressed token response as JSON and failed with `expected value at line 1 column 1`. The Codex token request advertises `accept-encoding: zstd,gzip` for Codex CLI parity, and `auth.openai.com` answers with `content-encoding: gzip`; the vendored ureq build has no gzip feature, so the compressed bytes reached `serde_json`. The token response reader now decodes a gzip body in-tree with `miniz_oxide`, verifying the gzip checksum and length, so the authorization-code exchange and refresh both parse their token response again. The request header stays as pinned.
