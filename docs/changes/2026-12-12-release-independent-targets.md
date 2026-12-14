---
version: 0.1452.0
shares: #2363 both edit .forgejo/workflows/release.yml: this branch changes the runner label, the plan step and adds the alert job, #2363 adds signing steps between the SDK and build steps; whichever lands second merges main
cut: none scripts/release_build.sh
---
The nightly release failed four nights running, 2026-12-09 to 12-12: the fat-LTO Mac link was killed for memory at about 5.0 GB inside the 5 GB cap of the general CI runners, and because the three targets built in one script, the one failure held back the Linux x86_64 and Linux arm64 binaries as well. Nobody was told. The release job now runs on the `release` runner lane, which the infra repository #785 gives a 7 GB cap. A target that fails to build is dropped and the others are published; the job then fails, naming what was dropped, so a partial release is never green. A release that fails or times out opens an issue titled "Nightly release failed", assigned to the owner, or comments on it when it is already open. Deliberate ceiling: a partial release still becomes the forge's latest, so `yi update` on the missing platform errors until the next release, and rerunning the job does not add the missing archive.

The weekly catalog drift check never filed its issue: the lookup it runs before creating one passed no payload and raised, and `|| true` in the hygiene workflow hid the error. The lookup now passes one.
