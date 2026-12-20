# Dependencies

Every dependency a crate manifest names; review holds a manifest to this table. Versions are declared once in the root `[workspace.dependencies]`; a crate manifest adds `{ workspace = true }` and features only. The manifests are frozen: a task that needs a dependency that is not here says so in its report and stops short of adding it.

| Crate | Version or path | Used by | Why |
|---|---|---|---|
| `rune` | the fork at the pinned revision (no `ogg-audio`, no `dbus`; `native-file-dialog` on) | yd-ui, yd-panes, yi-desktop, yi-phone | The UI framework: windows, layout, text, headless tooling. `native-file-dialog` gives `Tx::open_folder` and `Tx::open_file` the Mac's own panels, which a headless script answers with `file-dialog`. |
| `rfd` | 0.17.2, through Rune's `native-file-dialog` | rune | The Mac's open and folder panels. Measured: one crate more in the macOS graph (its `objc2` 0.6 family is already there), the dist binary 41,442,768 to 41,500,464 bytes (+57,696), nine lock entries that build only for Linux (the feature also turns on Rune's `dbus`; `cargo audit` lists three of them as allowed unmaintained warnings). Considered: an `NSOpenPanel` in `yd-mac`, which cannot sit behind Rune's dialog seam without patching Rune, so the native path would be a second one no headless test reaches. |
| `rune-kit` | the fork at the pinned revision (feature `markdown`) | yd-ui, yd-panes, yi-desktop, yi-phone | Rune's components: Markdown, `FileTree`, `DiffView`, syntax colour, tab strip, pop-ups. |
| `rune-psychoscript` | the fork at the pinned revision | yd-panes, yi-desktop | Script panes: upstream Rune's sandboxed JavaScript engine, pure Rust. It brings `psychoscript` (from git, pinned by Rune) and the `oxc` parser crates. |
| `rune-notify` | the fork at the pinned revision | yi-desktop, yi-phone | System notifications. |
| `yi-types` | `../crates/types` | yd-core, yd-sources, yi-phone | Yi's wire and session types; in yd-sources, the browser's mouse and key input (`cdp::MouseInput`, `KeyInput`) that `yi-browser` takes; in yi-phone, the pairing channel's constants and shapes (`pairing`, `pairing_wire`), read and never copied. |
| `yi-browser` | `../crates/browser` | yd-sources, yd-panes, yi-desktop | Yi's client-local browser crate: Chrome frames and input for the web pane in yd-sources; in yd-panes the page file a fence or a picture is written as; in yi-desktop the trace sink. Adds no crate to the lock beyond itself. yi-phone links it through both and starts nothing with it: a page opens through the web feed, which the phone refuses. |
| `yi-orb` | `../crates/orb` | yd-core, yd-panes | The thought-orb the TUI draws: its states, their loops and the morphs between them. yd-core reads a thread's state with `OrbState::of_turn`, the order and the wait, tool and plan tables the TUI reads; yd-panes steps the `Orb` and draws its frames as discs. Its kitty painter is compiled and never called. Adds no crate to the lock beyond itself: `miniz_oxide` 0.9.1 is already there. |
| `yi-lsp` | `../crates/lsp` | yd-sources | The shared language-server registry, stdio protocol and process lifecycle. Desktop keeps its own feed projection and checked edit planner. |
| `serde` | 1.0.229 (`derive`, `std`) | yd-core, yd-sources | Wire shapes, rows, theme files. Same version Rune's lock uses. |
| `serde_json` | 1.0.154 (`std`) | yd-core, yd-sources, yi-phone | The wire, fixtures, theme files, and the language-server and debug-adapter protocols, which are hand-written here instead of taken from a protocol crate. Yi turns on `preserve_order` through yi-types. In yi-phone: the hello each side of a pairing sends, and the host list file. |
| `thiserror` | 2.0.21 (`std`) | yd-core, yd-sources, yd-mac | Typed errors at crate boundaries. Same version Rune's lock uses. |
| `snow` | 0.9 (`default-resolver`), 0.9.7 in the lock | yi-phone | The pairing channel's two Noise exchanges (`XXpsk0` to pair, `KK` to connect) and its sealed frames: the crate, version and feature Yi's own side of the channel uses (the root `Cargo.toml`, YI_DESIGN.md 18.3), so both ends run one implementation and no cryptography is written here. With `spake2` it adds 25 crates to the lock (the RustCrypto ciphers and curve `default-resolver` selects, and the three below). Measured: the dist build of `yi-phone` for `aarch64-apple-darwin` goes from 61,348,104 to 61,941,896 bytes (+593,792) with them and the channel code that uses them. Considered: Yi's own channel code in `crates/acp`, which is tokio and which Desktop may not depend on. Asked for by #2834. |
| `spake2` | 0.4.0 (`getrandom`) | yi-phone | The pairing code's key agreement: SPAKE2 over Ed25519, the crate, version and feature Yi's side uses, so a guess at the code costs one live exchange with the host and nothing can be tried offline. Asked for by #2834 once #2851 moved the channel to it. |
| `hkdf` | 0.12, 0.12.4 in the lock | yi-phone | HKDF-SHA256 for the relay id and the pre-shared key. Already in the lock under `spake2` (with `hmac`), so no crate enters it. It replaces `ring`, which the first cut of #2834 took for PBKDF2 and HKDF: with the slow stretch gone, two HKDF calls did not earn a crate whose build script compiles C and assembly for each iOS target. Yi's side still derives with `ring`; the fixture, computed by neither, holds the two to the same bytes. |
| `sha2` | 0.10, 0.10.9 in the lock | yi-phone | The hash `hkdf` is asked for. Already in the lock under `snow` and `spake2`. |
| `rand_core` | 0.6, 0.6.4 in the lock | yi-phone (tests) | The trait a test's fixed SPAKE2 input implements, so the recorded pairing replays byte for byte. Already in the lock under `spake2`. |
| `zeroize` | 1.9 (no default features), 1.9.1 in the lock | yi-phone | Wipes the phone's private key, and the 64-byte copy handed to the Keychain, when each is dropped. Already in the lock through Rune, so no crate enters it. `snow` keeps a copy of the key of its own for the length of an exchange and does not wipe it. |
| `vt100` | 0.15 | yd-sources, yd-ui | Terminal escape-code parsing (the source) and the parsed screen the terminal surface draws (the UI). The crate Yi's console uses. |
| `rustix` | 0.38 (`fs`, `process`, `std`, `stdio`; yd-sources adds `pty`, `termios`) | yd-sources | The PTY and its window size. The crate Yi's console uses. |
| `base64` | 0.22 (`std`) | yd-sources, yd-panes | Decodes browser frames and carries a far terminal's bytes in yd-sources; encodes photos and pasted images in yd-panes for a far host. Already in the lock through Rune. |
| `png` | 0.18 (no default features) | yd-ui | Decodes a browser frame to RGBA on the source's thread, into the one `Pixels` a screen draws. The version Rune itself depends on, so no crate enters the lock; Rune's own `ImageCache::load` decodes on a worker into a new image and cannot fill a screen's fixed `Pixels`. |
| `zune-jpeg` | 0.5.15 (`neon`, `std`, `x86`) | yd-ui | Decodes a far host page's JPEG frame to RGBA on the source's thread, into the one `Pixels` a screen draws: a photograph is 27 KB a frame as JPEG and 800 KB as PNG, which over a relay is a tap answered in under a second or in six. Already in the lock through Rune at this version, so no crate enters it; Rune's `ImageCache::load` decodes a JPEG on a worker into a new `Image`, where a `Screen` fills its own `Pixels` from an RGBA buffer the source's thread has in hand (#2932, the owner's word for the manifest). |
| `objc2` | 0.5.2 | yd-mac | The Objective-C runtime binding Rune itself links for AppKit. |
| `block2` | 0.5 | none | Declared for AppKit callbacks; the status items did not need it. |
| `objc2-foundation` | 0.2.2 | yd-mac | Foundation types for the status items; Rune's version. |
| `objc2-app-kit` | 0.2.2 | yd-mac | `NSStatusItem` and `NSMenu`; Rune's version. |
| `yd-core` | `crates/core` | yd-sources, yd-ui, yd-panes, yi-desktop, yi-phone | Model, reducer, wire client; no pixels. |
| `yd-sources` | `crates/sources` | yi-desktop, yi-phone | Feeds from outside the app; the only place a process is spawned. yi-phone links it for the wall clock (`server::clock`, the one place the `har` gate allows it), the terminal's `Screen` and the base64 of a far terminal's bytes, and starts none of its sources. |
| `yd-ui` | `crates/ui` | yd-panes, yi-desktop, yi-phone | The window state, the pane contract and the engines on Rune. |
| `yd-panes` | `crates/panes` | yi-desktop, yi-phone | One module per pane. |
| `yd-mac` | `crates/mac` | yi-desktop | The one crate allowed `unsafe` (menu-bar status items). |
| `yi-phone` | `crates/phone` | none | The iPhone and iPad app: a library every gate builds and tests on a Mac and on Linux, and a binary of one line that `just ios-sim` bundles. Its pairing channel brings `snow` and `spake2`; `just ios-check` compiles it, core, ui, panes and the three Rune crates Rune's own checks never build for iOS (`rune-kit`, `rune-notify`, `rune-psychoscript`) for `aarch64-apple-ios` and `aarch64-apple-ios-sim`. |

## The Rune pin

Rune comes from `https://github.com/jackmaxwil/rune` at one full revision, never a branch: a branch moves under the lock file. The four Rune crates and the five `[patch.crates-io]` entries share it, so moving the pin is one search and replace in `Cargo.toml`, then `cargo update -p rune` and `cargo deny check` (`deny.toml` takes git sources by `rev` only). A first build fetches Rune from GitHub and caches it under `~/.cargo/git`. `yi-types` and `yi-browser` are this repository's own crates, so they are always at the commit being built.

| Source | Revision | What it is |
|---|---|---|
| the Rune fork | `dc2d14f931dbe7e8cd3e736ef433f68920b67ef7` | branch `yi-desktop`: the fork at `039e60013a2e87d3e232ce238a9801d189f9d4df` (upstream `dev@f879114b5`, 2026-12-08, with the titlebar and the two pacing patches of `docs/rune-patches.md`) plus three commits, the iOS face check, the iOS touch through the zoom and UIKit's view of an app-side select-all. The old pin `1fab9bb1` stays reachable on branch `yi-desktop-smooth`. |

## What later waves use instead of a new dependency

| Need | Answer |
|---|---|
| Docker, launchd, git | The `docker`, `launchctl` and `git` commands, started in `yd-sources`, their JSON or text read with `serde_json` and `str`. |
| Language servers, debug adapters | Hand-written message types over `serde_json` on the child's stdio. |
| Watching theme and settings files | A worker thread that compares modification times. |
| PNG frames from the browser | `base64` in the source, then `png` in `yd_ui::screen::surface::Screen::push_png`, into `Pixels`. A far host page's frame is a PNG or a JPEG: `Screen::push_picture` reads which from its first bytes and decodes a JPEG with `zune-jpeg`. |
| An async runtime | None: threads and bounded channels. |

## What `just supply` reports in Rune's tree

`deny.toml` keeps every rule strict for this workspace and scopes the graph to the two macOS targets. Rune's own tree is excepted by name there: duplicate versions inside `rune`, `rune-kit`, `rune-psychoscript` and `rune-notify` are skipped; Rune's path dependencies without a version are a warning; one git source is allowed (`psychoscript`, pinned to a revision by Rune). Turning off Rune's `ogg-audio` and `dbus` features keeps the MPL-2.0 audio codecs and the unmaintained `zbus` crates out of the graph. Upstream `4a2e4379` brought four crates through `rune-taffy`: `stacker` 0.1.25 (deep layouts continue on a grown stack), `psm` 0.1.32 (its build script compiles assembly), and `psm`'s build dependencies `ar_archive_writer` 0.5.5 and `object` 0.39.1; `ar_archive_writer`'s licence, `Apache-2.0 WITH LLVM-exception`, is allowed for that crate alone. The owner confirms these exceptions (see the plan's status file).
