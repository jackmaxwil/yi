---
version: 0.1411.0
issue: Closes #2828
cut: none desktop/crates/app/src/shell/sidebar.rs
---
Yi Desktop's thread list moved from the Mac app's sidebar into `yd-panes` as `thread_list`, so a
second app can draw the same list. The Mac sidebar keeps its heads, width and edge drag and draws
the list under them; what the Mac draws is unchanged, every sidebar scene rendering byte for byte
as before. The list reads the branch a project is based on through a function its caller passes,
so a client with no git feed draws it with none; the new `shell/thread-list` scene shows that at
390 by 844.
