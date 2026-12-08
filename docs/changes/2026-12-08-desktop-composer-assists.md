---
ledger+: desktop app | the composer lists emoji after `:` and two letters and Yi's addresses (`yi://`, `history://`, `kernel://`, `local://`, `family://`) once a scheme name and a colon are typed, Return or a press takes a row, and a closed `:name:` outside code becomes its emoji, as the terminal's composer does (`shell::view::tests::lists::a_colon_and_two_letters_list_emoji_and_return_takes_the_first`, T0)
ledger+: desktop app | the composer marks misspelled words with the Mac's own checker, the terminal's source, and its right-click menu offers the checker's guesses and Learn Spelling (`shell::view::tests::spelling::a_misspelled_word_in_the_composer_offers_the_macs_guesses_in_its_menu`, T0)
---
Yi Desktop's composer now offers the terminal's other completion lists beside `@` files and `/`
commands.

- `:` and two letters list the emoji whose names they start (`:th` lists 👍, 👎 and 🤔), from the
  terminal's own table; Return or a press puts the emoji in place of the word. A `:name:` typed
  closed becomes its emoji at once, except inside inline code or a code fence, and `std::x::y`
  or `10:100:` keep their colons.
- A scheme name and a colon (`yi:`, `kernel:`) list Yi's addresses that start with it, the five
  the terminal lists, and taking one writes the address.
- `$` skill names are not listed yet: Yi's server offers no method that lists skills, and the
  skill discovery rules live in `yi-runtime`, which Desktop does not depend on.

The composer also marks misspelled words, with the Mac's own spelling checker: the same
`NSSpellChecker` the terminal's composer asks, reached through Rune's text field. A right-click
on a marked word lists the checker's guesses and Learn Spelling.

- Words inside code are marked too: the terminal masks code fences, inline code and paths
  before it checks, and Rune's field takes no mask.
- Autocorrect is not here: the terminal's is off unless `tui.autocorrect` turns it on, and
  Rune offers no correction call to ask the checker for one.
