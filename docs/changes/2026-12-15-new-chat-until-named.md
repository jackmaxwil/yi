---
version: 0.1578.0
issue: Refs #1719
raise: crate console +160, tests +127, comments +12
growth: +160 the label and the one-time print-in of a new name; weighed dropping the print-in, which is most of the size, and naming with a model call at submit
ledger~: console sidebar | one line per session: its slot, tile, label and state glyph | one line per session: its slot, tile, label (New chat until the first prompt names it, printed in once over a third of a second) and state glyph
---
An unstarted chat says `New chat`, not `untitled`. The word was document vocabulary — an artifact saved before it had a name — and a chat nobody has typed into is not an artifact. `New chat` is what the session is, it is what every other chat product calls it, and it is still findable by search.

The first prompt still names the session at submit: the daemon takes the prompt's own first words on the frame (`session_title`, at most 48 characters), the summarizer's title replaces them when the first turn ends, and a session restored from disk appears with its stored name whole. A titler that fails leaves the prompt's own words in place rather than a permanent placeholder.

The first name a session earns prints in over 300 ms, one character a step, in the sidebar's row for it. The pane's title line and the window title take the name whole, and a rename swaps in whole: the reveal is for a name that was not there, not for every name that changes. A row the console never saw as `New chat` draws its name whole, so a resumed session does not reprint its title.
