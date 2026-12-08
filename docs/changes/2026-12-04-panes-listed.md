---
version: 0.1351.0
cut: none desktop/crates/ui/src/grid_view/picker/places.rs
---

Every pane kind is in the Panes panel, so a pane nobody has opened yet is one press away.

Before, the panel's "Not open" section listed only the kinds with something to show. A pane that
had never run was invisible there: the only route to it was the command box and its name. Now
every kind a window can hold is listed, dimmed and marked "nothing yet" until it has something to
show, and the press that opens one is the same press.

Settings and Themes stay out of the list, because they open a window of their own.
