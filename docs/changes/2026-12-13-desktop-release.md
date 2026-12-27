---
version: 0.1569.0
decisions: D915
issue: Refs #2354
growth: +465 Yi Desktop's step in yi update: find the installed app, read its bundle version, verify the release archive through the binary's own digest and signature path, unpack it beside the app, check the staged version, swap it in, and name the old app when an earlier swap was cut short, about 160 lines, plus five tests in the same file; weighed folding it into publish(), which installs one file and merges skills, and dropped that because the app swaps whole and independent of yi's version; the shared download-and-verify half moved into fetched() rather than being copied
raise: crate cli +465, tests +279, comments +9
cut: none crates/cli/src/update.rs
cut: desktop/tools/package/package.py | manifest = tomllib.loads((ROOT / "Cargo.toml").read_text()) | the bundle carries Yi's version, which yi update compares, not the desktop workspace's 0.0.1
decision: The nightly release cross-builds Yi Desktop for Apple silicon on the forge's Linux release runner through zig, seals the bundle with rcodesign (ad hoc until all five `APPLE_*` secrets are set, then with the Developer ID and the hardened runtime, notarised and stapled), ships it as a signed tar beside the yi archives on the forge and on GitHub, and `yi update` replaces an installed `~/Applications/Yi Desktop.app` from it; this amends D603 and YI_DESIGN §17.5, which said no forge runner builds the app | the owner asked for Yi Desktop to ship the way the terminal binary does and for `yi update` to update it; the app is pure Rust for the Mac target, so zig links it against the SDK's framework stubs once each framework is passed once, a tar is what `yi update` can verify and swap in by two renames, and nothing off a Mac makes a dmg | drop the package_desktop.sh line from scripts/release_build.sh and the desktop module from crates/cli/src/update.rs; an installed app stays as it is
shares: #2823 both widen the same asset globs in the justfile's publish and scripts/mirror/publish.sh, for yi-host and yi-desktop, and add a module to crates/cli/src/update.rs; whichever lands second keeps both globs and both mod lines
shares: #2937 this branch edits only the justfile's publish recipe
shares: #2954 this branch edits only the justfile's publish recipe
shares: #2957 this branch edits only the justfile's publish recipe
shares: #2866 this branch edits only YI_DESIGN §17.5's last sentence
shares: #2926 this branch edits only YI_DESIGN §17.5's last sentence
shares: #2929 this branch edits only YI_DESIGN §17.5's last sentence
shares: #2938 this branch edits only YI_DESIGN §17.5's last sentence
shares: #2943 this branch edits only YI_DESIGN §17.5's last sentence
shares: #2363 this branch adds Yi Desktop's signing step and the Developer ID secrets-to-files step to release.yml, under the YI_APPLE_* names that pull request uses, so it can drop its own copy of that step when it rebases
shares: #3118 both carry the TUI Developer ID signing work in release.yml, package.sh, apple_sign.sh, apple_signature.py and env_vars.json; this branch keeps those files and fixes its review findings
shares: #3117 both carry the desktop release and signing work; this branch keeps those files and fixes its review findings
shares: #3152 this branch edits only YI_DESIGN §17.5's last sentence
shares: #3141 this branch edits only YI_DESIGN §17.5's last sentence
shares: #3137 this branch edits only YI_DESIGN §17.5's last sentence
shares: #3136 this branch edits only YI_DESIGN §17.5's last sentence
shares: #3122 this branch edits only YI_DESIGN §17.5's last sentence
ledger~: `yi update` | a Mac archive linked through zig against a trimmed macOS SDK and static x86_64 and arm64 Linux ones; | a Mac archive linked through zig against a macOS SDK cut to link stubs, static x86_64 and arm64 Linux ones, and Yi Desktop for Apple silicon as `yi-desktop-<version>-aarch64-apple-darwin.tar.gz`, the bundle sealed by rcodesign (ad hoc until the Developer ID secrets exist); the update then replaces an installed `~/Applications/Yi Desktop.app` from that archive under the same digest and signature checks, by two renames, never while the app runs, leaves it on any failure and says what it did in one line (`update::desktop::tests::a_signed_release_replaces_the_installed_app`, T0);
---
The nightly release now builds Yi Desktop for Apple silicon and publishes it beside the `yi` archives, on the forge and on GitHub, as `yi-desktop-<version>-aarch64-apple-darwin.tar.gz` with its sha256 and ssh signature. The forge's Linux release runner cross-builds the app through zig, against a macOS SDK cut to link stubs that now carries every framework's `.tbd` (the old cut held only CoreFoundation and Security). `scripts/zig_once.py` hands zig each `-framework` once: zig kept every crate's repeat, and dyld refused the first cross-built app with "duplicate linked dylib". A failed desktop build drops that one archive and the rest still publish.

`scripts/apple_sign.sh` seals the bundle with rcodesign every night. With none of the five `APPLE_*` secrets set, the seal is ad hoc: macOS offers "Open Anyway" for a downloaded copy instead of calling it damaged, which an unsealed bundle gets. With all five set, the bundle is signed with the Developer ID and the hardened runtime, Apple notarises it and the ticket is stapled. A partial set fails the release naming the missing one, so going back to the ad hoc seal means unsetting all five.

The app is built with the same path remapping as `yi` (`scripts/build_dist.sh`), now widened to the builder's home, cargo and rustup folders and the git checkouts Rune builds from. Without it the bundle named the builder's home, and the scan before the GitHub release refuses that and uploads nothing, `yi` included.

`yi update` now updates Yi Desktop too, when it is installed at `~/Applications/Yi Desktop.app`, where `just install` in `desktop/` puts it. It checks the archive's digest and signature exactly as it checks the binary's, unpacks it beside the app, checks the bundle's version is the release's, and swaps it in by two renames: the installed app moves to `Yi Desktop.old-<pid>` beside it, then the new one moves in. An update cut short between the two leaves the old app there, and the next `yi update` prints its path. It leaves the app alone while the app runs, on any failed check, and when the night's release carries no desktop archive, and says what it did in one line. The app's bundle version is now Yi's version, the one its build already compiled in.
