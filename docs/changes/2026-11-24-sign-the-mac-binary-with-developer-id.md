---
version: 0.1568.0
decisions: D914
issue: Refs #2353
decision: The nightly release signs the Mac `yi` with the owner's Developer ID and has Apple notarise it, on the forge's Linux runner through a pinned `rcodesign` | the release is cross-built on Linux and no forge runner is a Mac, a downloaded `yi` carried only the linker's ad hoc signature, and rcodesign signs and notarises from Linux with a certificate and notary key the job reads from secrets as files | unset all five `APPLE_*` secrets and the release ships as before (a partial set stops it), or drop the `apple_sign.sh` line from `scripts/package.sh`
cut: scripts/package.sh | ( cd target/package && shasum -a 256 "${name}.tar.gz" > "${name}.tar.gz.sha256" ) | the checksum and ssh signature moved into scripts/seal_archive.sh so the binary and app archives share one seal
---
The nightly release can now sign the Mac `yi` with a Developer ID certificate and the hardened runtime and send it to Apple's notary service. `scripts/package.sh` signs the copy it packs, never the build output, through `scripts/apple_sign.sh`; `scripts/apple_signature.py` then reads the signature back by the Mach-O format, without the tool that wrote it, and refuses an ad hoc one or one without the hardened runtime. With the release's five `APPLE_*` secrets unset, the archive ships as it did and the log says the binary is not Apple-signed; with the certificate set, a failed signature or a rejected notarisation fails the release. A bare executable cannot carry a stapled ticket, so macOS reads the verdict online. #2353
