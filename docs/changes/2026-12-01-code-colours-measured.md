---
version: 0.1211.0
decisions: D660
issue: Refs #2515
decision: the built-in dark truecolor code colours are their own measured set, no longer the palette's roles: each kind sits at least 12 Oklab units from every other and from the text and 7:1 on the ground, a shell line's commands are the only bold words, and flags and symbol operators are kinds of their own (revises code colours taken from the palette's roles with bold keywords) | the owner, shown strings 1.08:1 from the text, flags and variables in one purple and bold on `&&` and `;`, picked this set from side-by-side renders of his own commands: "Build G" | reversible by giving `Theme::syntax_style` the palette roles back and dropping the `Flag`, `Operator` and `Command` tokens
ledger+: TUI | code is coloured by kind in a measured built-in set, a shell line bolding its commands and giving flags, operators, strings and variables a colour each (`highlight::the_built_in_code_colours_stay_apart_and_clear_of_the_ground`, T0)
cut: none crates/tui/src/highlight.rs
---
Code is easier to read. On a dark truecolor terminal the built-in colours for code are a new set, measured so that every kind is clearly apart from the others and from the plain text: strings no longer read as white, and flags no longer share a colour with variables. In a shell command the commands are bold and nothing else is; `&&`, `|`, `;` and redirects are a quiet grey instead of bold purple; flags are yellow; `~` is plain. Keywords lose their bold in every language, and symbol operators take the same grey. A theme file's own colours still win, and 256-colour, 16-colour and light terminals keep their colours.
