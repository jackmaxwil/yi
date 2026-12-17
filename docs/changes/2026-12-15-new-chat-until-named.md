---
raise: crate console +169, tests +138, comments +15
growth: +318 the name reveal, the chime, the tab mark, the avatar ground and the settings read; weighed moving the name reveal and the credential stores into their own modules, and every file past its ceiling was split instead
ledger~: console sidebar | one line per session: its slot, tile, label and state glyph | one line per session: its slot, tile, label (New chat until the first prompt names it, printed in once over a third of a second) and state glyph
---
An unstarted chat says `New chat`, not `untitled`. The word was document vocabulary — an artifact saved before it had a name — and a chat nobody has typed into is not an artifact. `New chat` is what the session is, it is what every other chat product calls it, and it is still findable by search.

The first prompt still names the session at submit: the daemon takes the prompt's own first words on the frame (`session_title`, at most 48 characters), the summarizer's title replaces them when the first turn ends, and a session restored from disk appears with its stored name whole. A titler that fails leaves the prompt's own words in place rather than a permanent placeholder.

The first name a session earns prints in over 300 ms, one character a step, in the sidebar's row for it. The pane's title line and the window title take the name whole, and a rename swaps in whole: the reveal is for a name that was not there, not for every name that changes. A row the console never saw as `New chat` draws its name whole, so a resumed session does not reprint its title.
