---
issue: Closes #3176
cut: none desktop/docs/deps.md
cut: none desktop/crates/ui/src/grid_view/picker/panel.rs
cut: none desktop/crates/ui/src/code/colour.rs
cut: none desktop/crates/ui/src/chrome/tabs.rs
cut: none desktop/crates/panes/src/web/bar.rs
cut: none desktop/crates/panes/src/logs/pane/tests.rs
cut: none desktop/crates/panes/src/chat/tools.rs
cut: none desktop/crates/panes/src/chat/pane/environment.rs
cut: none desktop/crates/app/tests/popup.rs
cut: none desktop/crates/app/src/windows/places.rs
cut: none desktop/crates/app/src/windows/hub.rs
cut: none desktop/Cargo.lock
shares: #3165 it renames the press handlers in the files that pull request changes; this branch holds that one
shares: #3167 it moves the Rune pin past the one that pull request sets; this branch holds that one
shares: #3169 this branch holds that one
shares: #3173 it renames the press handlers in the files that pull request changes; this branch holds that one
cut: none desktop/crates/app/src/shell/view/tests/spelling.rs
---
The desktop and phone apps run on upstream Rune of 2026-12-22, about 5,150 commits past the last
pin, plus nine commits of the fork's own. On a phone a second quick swipe adds to the first one's
speed, as the system's own lists do, so a long chat or diff goes by faster. The apps' lock file names 269 crates where it named 537.

Rune's behaviours are cargo features now, and the workspace names the ones the apps use. The
headless flags the scenes and journeys take come from `yi-desktop`'s `tooling` feature, which its
tests turn on and the shipped app does not have.
