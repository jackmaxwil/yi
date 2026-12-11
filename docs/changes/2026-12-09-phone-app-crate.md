---
version: 0.1415.0
decisions: D859
issue: Closes #2831
cut: none desktop/docs/deps.md
decision: a phone and tablet app is in scope as a second app inside `desktop/`, sharing Desktop's model, panes and wire client; §1.2 keeps excluding any GUI outside `desktop/` (amends D603) | the owner asked for Yi on iPhone and iPad (#2826), and the pinned Rune revision already carries an iOS shell, so the second client is one crate over the code Desktop already gates | delete `desktop/crates/phone` and the two iOS targets in `desktop/deny.toml`
---
Yi runs in the iPhone simulator, joined to this Mac's daemon: `desktop/crates/phone` is the
phone and tablet app, a library with a binary of one line.

- Under 720 points the window shows the thread list, then the picked conversation under a row
  that goes back to the list; at or over 720 the list sits beside the grid. The window keeps
  inside the safe area and above the keyboard. The narrow view of #2830 replaces the one call
  that draws the conversation.
- In a simulator the app joins the Mac's own `~/.yi/daemon.sock`, found through the
  `SIMULATOR_HOST_HOME` the simulator gives its apps, or the socket `--socket <path>` names. It
  starts no daemon, and with none running the list stays empty. On a real phone it joins
  nothing yet; pairing is #2834.
- A feed only the host can fill is refused once with "This needs the host to send it."
- `just ios-check` compiles core, ui, panes, the phone app and Rune's `rune-kit`, `rune-notify`
  and `rune-psychoscript` for `aarch64-apple-ios` and `aarch64-apple-ios-sim` and is part of Desktop's `just check` on a Mac; elsewhere it says it
  skipped. `just ios-sim` builds the app and installs and starts it on the booted simulator
  with the bundler of the Rune revision cargo fetched.
- A page fence's "View the page" and a picture's press do nothing on the phone: both open
  through the web feed, which only the host can fill (#2843).
- Follow-up: `docs/YI_DESIGN.md` §1.2 still reads "the Mac client of `yi serve`", which this app
  makes stale; the line is edited once the open pull requests that change that file have landed.
