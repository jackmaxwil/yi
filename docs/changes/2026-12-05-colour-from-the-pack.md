---
version: 0.1307.0
decisions: D784
issue: #2667
decision: a tool result's language is read from the grammar pack and from the block's own rows, never from a second hand-kept extension list, a file's name without a dot or the result's first line, and the scope of a token is resolved by syntect's own selector matching instead of a hand-ordered prefix table | each of the three was measured painting the same kind of row two ways in one card: a Nix or Terraform name white in prose and coloured when read, a `Makefile` hit grey with its location, `git log -p` plain beside `git diff` coloured, and `Some(` blue in Rust and plain in Dart | reversible by restoring the table and the inference from this file's `cut:` lines, one commit
raise: crate tui +77, tests +208, comments +18
ledger+: TUI | a file a reader names keeps its hue and a hit on it keeps its location and its grammar, dotted extension or a name the pack knows (`result_paint::a_hit_on_a_file_without_an_extension_keeps_its_location_and_its_grammar`, `markdown_render::a_named_file_takes_a_hue_whatever_its_extension_is`, T0)
ledger+: TUI | a result's grammar is read off its first twenty rows, so a patch behind a `commit` line is coloured and an unparsed row keeps the block's grammar (`result_paint::a_result_with_a_preamble_still_finds_its_grammar`, `result_paint::a_row_no_shape_matches_keeps_the_blocks_grammar`, T0)
ledger+: TUI | a painted card's body is parsed once and kept on the cell, where a redraw parsed every row again (`cell::tests::a_second_paint_of_one_card_parses_nothing`, T0)
ledger+: TUI | a grammar pack that does not decode says so once at a session start, where it drew every result plain and said nothing (`highlight::a_pack_that_does_not_decode_is_an_error_not_a_default`, T0)
cut: crates/tui/src/highlight.rs | fn with_inferred(line: &str, runs: Vec<(usize, usize, Token)>) -> Vec<(usize, usize, Token)> { | a word's shape is not a scope: only the pack decides, so `Some(` no longer reads as a call in fifteen languages and as a word in the other twenty-nine
cut: crates/tui/src/highlight.rs | fn scope_table() -> &'static [(Scope, Token)] { | the hand-ordered prefix table gives way to `ScopeStack::does_match`, which orders a match by depth and by length, the rule the row order was imitating
cut: none crates/tui/src/markdown/words.rs
cut: none crates/tui/src/result_paint.rs
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/rows.rs
---

Four repairs to one path, each measured on a real tool result before it was written.

A file's name is a file because the grammar pack says so. The highlighter keeps one set of 44
grammars; prose used to keep a second list of 44 extensions beside it, and the two drifted: a Nix,
Terraform, Protobuf, Zig, Haskell, Elixir or Dart name drew white in a message and coloured in a
`read` of the same file. Prose now asks the pack, and keeps a short list only for the files a
grammar will never draw (png, jpg, gif, svg, pdf, txt, csv, lock, log, webp).

A hit names its own grammar whether or not its file has an extension. `rg` output on a `Makefile`
or a `Dockerfile` used to print as prose, its `path:12` location grey with it, because a row's
grammar was taken only when the name held a dot. A name the pack knows by name counts now, while a
bare word that only matches an extension (`go`, `c`) still does not, which is the case the dot was
there for.

A result's grammar is read from its first twenty rows, not its first one. A patch behind a
`commit` line — `git log -p`, a build log with a preamble — drew in one tone while `git diff` drew
tinted. The first lead wins in a fixed order: a patch, then JSON, then a first line only a grammar
answers to. A row no shape matches keeps the block's grammar instead of falling back to prose,
which was the row above coloured and the row below not.

Colour costs what it costs, once. The painted body is kept on the cell, keyed by the palette, the
row count and whether the call still runs, so a redraw copies rows instead of parsing them: a
parse a row, a frame at a time. A line past 16 KB is not parsed at all, where it used to be parsed
and then have its spans thrown away. A pack that stops decoding is an error that names itself at
session start, not an empty set that silently draws everything plain.

The scope table and the word inference are gone. Token colour is resolved by syntect's
`ScopeStack::does_match`, which scores a match by depth and length, so the ordering the table kept
by row position is the engine's own rule. The inference guessed a function from a bracket and a
type from a capital letter in fifteen languages, which is why the same word was blue in Rust and
plain in Dart; the JavaScript and TypeScript plain-variable rows stay, because those grammars
scope every identifier a variable and the wall of magenta is a look, not a bug.
