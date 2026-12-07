# Your first session

Ten minutes from nothing to a reviewed change. You need a terminal with the kitty graphics protocol
([Ghostty](https://ghostty.org) or [Kitty](https://sw.kovidgoyal.net/kitty/)) and a git repository.

## 1. Install and sign in

```bash
curl -fsSL https://raw.githubusercontent.com/jackmaxwil/yi/main/scripts/install.sh | bash
yi login openrouter          # or any provider in Sign in
yi setup                     # pick a default model and permission mode
```

`yi setup` writes `model` and `permissions.mode` to `~/.yi/config.json`. [Sign in](sign-in.md) lists
every provider, subscriptions and local models included.

## 2. Ask a question

```bash
cd your-project
yi "what does this repo do?"
```

One answer prints and Yi exits. Nothing in the project changes: a question reads, it does not edit.

## 3. Open a session

```bash
yi                           # the console: chat, panes, settings
yi --solo                    # one chat and nothing else
```

Type a task, such as `add a test for the date parser`. In a git repository the session works in its
own [lane](../guide/lanes.md), a worktree on branch `yi/<session>`, so your checkout is not touched.

## 4. Answer the permission asks

In `auto` mode most reads and edits run at once, and commands run in a sandbox. When a call needs
you, a card asks: `y` allows it once, `a` always, `n` refuses. `/permissions` shows the mode.

## 5. Watch it prove the change

Once the session edits code, its todo list gains a "drive it live" step. The work does not close
until Yi has run the changed program and quoted what it printed. `/todo` shows the list.

## 6. Review, keep or undo

```bash
yi undo                      # put back the files the last turn changed
```

In the console, `⌥g` opens a diff pane for the focused session. `/land <title>` pushes the lane's
branch and opens a pull request; `/discard` throws the lane away.

## Next

- [How Yi works](../guide/how-yi-works.md): the kernel, plans and subagents behind what you saw.
- [Customize](../guide/customize.md): themes, keys and the helpers in the composer.
- [Console keys](../reference/keys.md) and [slash commands](../reference/slash-commands.md).
