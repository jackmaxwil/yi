---
version: 0.1573.0
raise: crate console +5, tests +61, comments +2
---
A working session's avatar is an orb on a transparent image, and on the selected row it sat on a dark square. The square was not the image: it was the two cells that stand in for the tile. When kitty graphics are on, the tile's letters are replaced by spaces so the avatar can be composited over them, and those spaces were a `Span::raw` — no style at all. Every other span on the row wears the row's background, so the blank kept the terminal's ground while the rest of the row wore the selection ground, and the transparent orb let it show through as a patch.

The tile text and the avatar image are two layers of one mark. The layer under the image has to wear the row's ground, or the image is composited over whatever the terminal had there. The fix is to carry the ground into the blank: `tile_span` takes the style, the rail and the full sidebar pass the row's own, and the child row keeps the plain ground it has always had.

The same rule caught the row's second line: a row with news draws a state line under the name, and its spans ended at the text, so the highlight stopped mid-row while the label line ran to the sidebar's edge. The state line now pads to that edge in the row's own ground.

Two console tests hold it: one draws a selected row with kitty on and asserts that the cells under the avatar wear the same background as the slot cell beside them, the other draws a row with news and asserts every cell of its state line wears the label line's ground to the sidebar's edge. Both fail on the old code with `left: Reset, right: Rgb(47, 51, 71)` — the terminal ground against the row's.

The reasoning that survives: a kitty image is composited over cells another layer already styled, so the layer under it is part of the image's ground. A span that means "blank here" is not a span that means "no style".
