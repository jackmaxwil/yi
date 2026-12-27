---
name: theme
description: >
  Look of the chat: tool calls and their results grey or coloured (`theme.callColor`,
  `theme.resultColor`), and the palette for a dark or a light terminal (`theme.dark`,
  `theme.light`). Use when
  asked to colour tool calls and their results, to make them grey again, or to
  change or write a theme.
match_phrases: |
  ask: change theme | switch theme | dark palette | light palette
  ask: write a theme | theme colors | tool results grey | make tool calls grey
  ask: colour tool calls | color tool results | turn off tool colors
  ask: result color | change chat colors | light terminal unreadable
  ask: use dark theme | use light theme | make my own theme
near_miss: |
  What is the theme of this essay?
  Pick colours for the chart in the report.
  What colour is the logo?
  Dark mode for my website, please.
  Add a dark theme to my website.
  Write them to a csv file.
---

# theme

Config in `~/.yi/config.json`; all of it is optional.

    "theme": { "callColor": true|false,   the code a tool call ran; unset or true: coloured
               "resultColor": true|false, a tool call's result; unset or false: one grey tone
               "dark":  "<name>",         the palette on a dark terminal; unset, built in
               "light": "<name>" }        the palette on a light terminal; unset, built in

## Grey or coloured tool cards

A tool card has two sides and a switch for each. The call is on unless set to `false`; the
result is off unless set to `true`, so a result is grey out of the box.

- `theme.callColor`: the code a call ran, a shell command or a notebook cell. On, it is
  highlighted by its language. Off, it is one tone.
- `theme.resultColor`: what came back, the rows of a read, an edit or a search, shell output and
  a notebook cell's output. On, all of it is coloured: files by their language, a program's own
  colour codes as colour, file paths in the path tint, and a word such as `FAIL`, `error`,
  `warning` or `ok` at the start of an output row. Shell output is coloured by the files its
  command printed (`cat`, `sed`, `head`, `tail`, `grep`), each search hit by its own file, and
  otherwise by what it holds (JSON, a diff, a script). Off, all of it is grey, one quiet tone on
  the plain ground: no language colour, no path tint, no coloured word and no colour a program
  printed. A read's line numbers are dimmer than its code.

Neither side mixes: a side that is off holds no colour, a side that is on has no grey code. The
rail, a failed call's red, an edit's added and removed rows and the tool's own label are the
card's frame and stay as they are.

`theme.toolColor` is the older single switch. It is read for the result wherever `resultColor` is
unset, and on it colours the call as well, so `"toolColor": false` leaves the call its own colour.

There is no setting per tool. Asked for "colour only on reads", say so and offer the two switches.

A person can flip them in the console's settings pane, Interface tab, rows "Tool call colour" and
"Tool result colour". Either way a change takes effect when the console or the solo chat next
starts.

## Palettes

`theme.dark` and `theme.light` each name a shipped theme or `~/.yi/themes/<name>.json`. The
console's settings pane and solo `/theme` list them, preview one as the list moves and save it
on Enter. A theme file's `colors` keys replace the roles Yi paints; a theme never changes
the two tool card switches.
