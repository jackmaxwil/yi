# Customize

Every setting here is a key in `~/.yi/config.json`, and the console's settings pane (`⌥,`) edits the
same file. The full list is [Configuration](../reference/config.md).

## Themes

```json
{ "theme": { "dark": "tide", "light": "chalk", "callColor": true, "resultColor": false } }
```

- **Palettes.** `theme.dark` and `theme.light` each name one of the 104 shipped themes or a file at
  `~/.yi/themes/<name>.json` in oh-my-pi's shape. `/theme` lists them and previews one as the list moves.
- **Tool cards.** Two switches. `theme.callColor` colours the code a tool call ran, a shell
  command or a notebook cell, and is on unless set to `false`. `theme.resultColor` colours its
  result: code by language, search hits, file paths and `FAIL`, `error` and `ok` words, and is
  off unless set to `true`, so a result is one grey tone with no colour at all out of the box.
  `theme.toolColor` is the older switch: on, it colours both sides; off, the call keeps its own
  colour and the result is grey.

## Helpers in the composer

Both are off until you name a model for them. A small fast model is the right pick.

```json
{ "models": { "rewriter": "openrouter/<fast model>", "suggester": "openrouter/<fast model>" } }
```

- **Rewriter.** A control on the composer's border reads `improve: off · short · medium · long`,
  stepped with `alt-i`. At any position but off, Enter shows the rewrite with your own words quoted
  under it, a second Enter sends it and Esc puts your words back. `rewrite.skill` names a skill to
  guide it.
- **Suggester.** After a turn ends and you pause two seconds, a dimmed next prompt appears in the
  empty box. Enter sends it, Space keeps it to edit, Esc dismisses it.

## Typing

- **Completion.** `/` lists commands, `$` skills, `@` files and `:` emoji. Tab takes what is drawn.
- **Spelling.** A misspelled word gets a curly underline; `tui.typos` false turns it off.
- **Follow-ups.** `/queue <message>` runs a message after the current turn instead of steering it.
- **Images.** `⌘V` pastes a clipboard image into the message.

## Keys

`keys` rebinds the composer:

```json
{ "keys": { "ctrl-j": "insert-newline", "alt-m": "open-model-picker" } }
```

The actions are listed in [Configuration](../reference/config.md#keys), and the console's own keys
in [Console keys](../reference/keys.md).
