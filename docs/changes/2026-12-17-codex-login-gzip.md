---
version: 0.1549.0
decisions: D907
raise: crate oauth +30, crate compress +56, crate types +27, tests +124
cut: none crates/oauth/tests/common/mod.rs
cut: crates/cli/src/update.rs | out.extend(miniz_oxide::deflate::compress_to_vec(tar, 6)); | the gzip test builder moved to crates/types/tests/support/gzip.rs
cut: crates/kernel/src/install/pinned.rs | out.extend(miniz_oxide::deflate::compress_to_vec(tar, 6)); | the gzip test builder moved to crates/types/tests/support/gzip.rs
cut: crates/kernel/src/install/tarball.rs | /// 8-byte trailer. Callers authenticate the bytes first, so the CRC is not re-checked. | the gzip decoder moved to yi-compress, which checks the CRC on every path
cut: crates/oauth/src/flow.rs | .set("accept-encoding", "zstd,gzip") | the token request advertises gzip only because yi has no zstd decoder
cut: crates/oauth/tests/codex_login.rs | "accept-encoding: zstd,gzip", | the token request advertises gzip only
cut: crates/runtime/src/page_host/pack.rs | fn crc(bytes: impl Iterator<Item = u8>) -> u32 { | the PNG CRC-32 moved to yi_types::compress::crc32
decision: the Codex token request advertises accept-encoding gzip only, the new yi-compress crate owns the gzip container shared by the token and tarball paths, and the pure CRC-32 lives in yi-types | ureq decodes no encoding and yi has no zstd decoder, so advertising zstd left the gzip token response failing the login and would fail a zstd response, while the tarball decoder and PNG CRC-32 were already duplicated | restore zstd,gzip in the token request once a zstd decoder is in the tree, and fold yi-compress back when another home fits
shares: #2823 another change to crates/cli/src/update.rs; this one only changes the gzip test helper
shares: #3069 another change to crates/oauth/src/flow.rs in a separate function; this one decodes the token response body
shares: #3122 edits other rows of docs/YI_DESIGN.md; this one edits the miniz_oxide row in §18.3
shares: #3117 edits other rows of docs/YI_DESIGN.md; this one edits the miniz_oxide row in §18.3
ledger~: openai-codex login | and matches Codex token-request headers for both refresh and authorization-code grants | and matches Codex token-request headers for both refresh and authorization-code grants except accept-encoding, which is gzip only
---
`yi login openai-codex` parsed a gzip-compressed token response as JSON and failed with `expected value at line 1 column 1`. The Codex token request advertised `accept-encoding: zstd,gzip`; `auth.openai.com` answers with `content-encoding: gzip`, and the vendored ureq build has no gzip feature, so the compressed bytes reached `serde_json`. The token response reader now decodes a gzip body through the shared `yi_compress::gunzip` (header, length and CRC-32 checked), and the token request advertises only `gzip`, which it can decode. Error-status bodies decode through the same reader, and the tarball and PNG paths now use the shared gzip and CRC-32 rather than their own copies.
