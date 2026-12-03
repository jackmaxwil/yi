# Yi Desktop

![Yi Desktop with code, a page, a diff and a chat](../media/desktop.webp)

Yi Desktop is a native Mac app on the same sessions as the console. It talks to `yi serve` over
ACP, so a session started in the terminal shows up in the app, and the other way round.

## Install

It is not signed yet, so you build it. You need a Mac, rustup and `just`; the app's toolchain
(Rust 1.99.1) installs itself from `desktop/rust-toolchain.toml`.

```bash
git clone https://github.com/jackmaxwil/yi && cd yi/desktop
just install                 # build Yi Desktop.app and put it in ~/Applications
```

`just install` keeps the app it replaces under `target/package/previous` and refuses while the
installed app is running. `--to DIR` installs elsewhere. It needs `yi` on your `PATH`: the app finds
a running `yi serve` or starts one.

## Find your way around

- **Places.** The chat sits beside three places: work (code, changes, the web app, reports), a
  narrow side column (files, agents, findings) and a shelf along the bottom (terminal, logs,
  trace). Panes of one place stack as tabs.
- **Panes open themselves.** Changes appears when the agent first edits, Agents with its first
  child, the web app with a page, IPython when a cell draws a picture. Each arrives as a quiet tab
  and never takes the keyboard. Right-click a tab for "Always open here" or "Never open by itself".
- **Fill and peek.** `⌘⇧↩` (or a pinch) gives one pane the window and gives the grid back. Space
  peeks at the file or line under the pointer without opening anything.
- **Open beside.** `⌘`-click a file to open it beside the code viewer, `⌥⌘`-click for a window.
- **Panes panel.** `⌥⌘0` lists what the session has open, by place.
- **The agent points.** When the model shows you a file, it waits as a tab with a dot unless you
  have left the app alone for ten seconds.

## Next

[Your first session](first-session.md) works the same here. The app's settings edit the same
`~/.yi/config.json` as the console ([Configuration](../reference/config.md)). How the app was
built: [docs/desktop](../desktop/README.md).
