---
name: theme
description: >
  Look of the chat: tool cards grey or coloured (`theme.toolColor`), and the
  palette for a dark or a light terminal (`theme.dark`, `theme.light`). Use when
  asked to colour tool calls and their results, to make them grey again, or to
  change or write a theme.
---

# theme

Config in `~/.yi/config.json`; all of it is optional.

    "theme": { "toolColor": true|false,   unset or false: every tool result is one quiet tone
               "dark":  "<name>",         the palette on a dark terminal; unset, built in
               "light": "<name>" }        the palette on a light terminal; unset, built in

## Grey or coloured tool cards

`theme.toolColor` decides every tool result at once: the rows of a read, an edit or a search,
shell output, and a notebook cell's output. The code a call ran, a shell command or a notebook
cell, is highlighted whatever it says.

- Unset or `false`: all of it is one quiet tone on the plain ground. No language colour and no
  colour a program printed. Three marks stay: a word such as `FAIL`, `error`, `warning` or `ok`
  at the start of an output row, the tint on a file path, and a read's dim line numbers. The
  rail, a failed call's red, an edit's added and removed rows and the tool's own label keep
  their colour too.
- `true`: all of it is coloured. Files by their language, shell output by what it holds (JSON,
  a diff, a script), a program's own colour codes as colour, file paths in the path tint.

There is no setting per tool. Asked for "colour only on reads", say so and offer the one switch.

A person can flip it in the console's settings pane, Interface tab, row "Tool card colour". Either
way it takes effect when the console or the solo chat next starts.

## Palettes

`theme.dark` and `theme.light` each name a shipped theme or `~/.yi/themes/<name>.json`. The
console's settings pane and solo `/theme` list them, preview one as the list moves and save it
on Enter. A theme file's `colors` keys replace the roles Yi paints; a theme never changes
`theme.toolColor`.
