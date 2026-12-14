---
version: 0.1501.0
issue: Closes #2965
cut: desktop/crates/panes/src/chat/composer.rs | let attach_chip = self.reading_chip(labels::ATTACH.to_owned(), Some(&PLUS)); | the owner, 2026-12-13: Attach and the permission mode are the plus menu's, on New chat's row as in a pane's, so every client draws one row
cut: none desktop/crates/app/src/shell/view.rs
cut: desktop/crates/panes/src/new_chat/view.rs | .equal_columns(MAX_CARDS) | the owner, 2026-12-13: on a 402-point phone three columns cut every word of the cards; they auto-fit, one full-width row each on a phone
cut: none desktop/crates/app/src/shell/view/tests/home.rs
cut: desktop/crates/phone/src/root.rs | // The app opens on the thread list: no thread shows until one is picked. | the owner, 2026-12-13: the phone opens on New chat, as Desktop does, and the list is one press away
cut: none desktop/crates/phone/src/root/tests.rs
shares: #2966 composer.rs: this branch stands on #2966 and gives the reading-size row the plus button and short model chip that branch made for the pane-size row
shares: #2985 phone root.rs, root/tests.rs and start.rs: that branch passes `native` to the phone's `app()` and keeps tests off the real home; this one changes the start screen, the theme fit and `keep_settings`, and whichever lands second keeps both
shares: #2981 phone start.rs: that branch adds JPEG frames to the far link; this one restores the theme beside the settings
shares: #2968 compact.rs: this branch makes the edge swipe's two distances public so New chat's back swipe reads them; that branch fills the tab bar
shares: #2980 phone start.rs: that branch adds a host page's frames to the far link; this one restores the theme beside the settings
---
The phone app opens on Desktop's New chat page, and paints Desktop's background gradient and
themes. Before this change it opened on its session list over a flat background.

- The phone's New chat is Desktop's own page (`yd_panes::new_chat::view::body`), drawn at the
  narrow view's zoom so its words are a phone's size. A row over it goes back to the sessions
  ("‹ Sessions") and opens the themes ("Theme"); a swipe in from the left edge goes back too.
  Sending starts the session and its conversation fills the window, as on Desktop.
- In a narrow window the page draws the pane-size composer with a one-line hint, and a 28-point
  greeting that wraps. The project, branch and findings chips are a finger tall and wrap onto a
  second line.
- The "pick up where you left off" cards lay out as many columns of at least 200 points as fit:
  three in a row on a Mac or a wide iPad, two then one on an iPad held upright, and one full-width
  row each on a phone. Three columns had cut every word at 402 points. A sideways scroller was
  weighed and dropped: it hides two of the three cards and its swipe fights the edge swipe back.
- An iPad's window at or over the grid's floor draws the session list beside New chat, as Desktop
  puts New chat in the grid's place.
- New chat's composer row is the pane's on every client: the plus button and its menu (attach,
  permission mode), then the model's short name, then send. The Attach and mode chips are gone
  from it.
- The background gradient and the glass tint are one function, `yd_ui::theme::wash::backdrop`,
  which Desktop's windows and the phone's root both paint. A theme picked on the phone is drawn at
  the phone's sizes and kept in its settings file, as Desktop keeps it. Before, the phone fitted
  its sizes to the theme it opened with, so a pick showed for one frame and then reverted.
- On a phone, the Themes pane draws its gallery alone; the value editor stays the Mac's. Desktop's
  Settings pane does not fit a phone yet (#2967).
- Scenes `start/mockup` and `start/ink` are the phone app's own (`yi-phone --scene`).
