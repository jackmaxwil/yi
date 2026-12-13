---
version: 0.1372.0
issue: Refs #2789
ledger+: desktop app | the composer lists emoji after `:` and two letters and Yi's addresses (`yi://`, `history://`, `kernel://`, `local://`, `family://`) once a scheme name and a colon are typed, Return or a press takes a row, and a closed `:name:` outside code becomes its emoji, as the terminal's composer does (`shell::view::tests::lists::a_colon_and_two_letters_list_emoji_and_return_takes_the_first`, T0)
ledger+: desktop app | the composer marks misspelled words with the Mac's own checker, the terminal's source, and its right-click menu offers the checker's guesses and Learn Spelling (`shell::view::tests::spelling::a_misspelled_word_in_the_composer_offers_the_macs_guesses_in_its_menu`, T0)
ledger+: desktop app | once a turn ends and the composer sits empty, Yi's suggester model is asked for a next prompt over `_yi/suggest` and it is greyed in the box: Return sends it, Space takes it to edit, Esc or Backspace drops it, any other key drops it and types (`shell::view::tests::suggest::return_sends_the_offered_prompt_and_space_takes_it_to_edit`, T0)
ledger+: desktop app | on a thread with a rewriter model the composer carries the terminal's rewrite control: ⌘I or a press picks off, short, medium or long, Return has Yi rewrite the draft over `_yi/rewrite`, Return again sends the rewrite and Esc puts the typed words back (`shell::view::tests::rewrite::return_rewrites_the_draft_return_again_sends_it_and_esc_puts_the_words_back`, T0)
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

After a turn, Desktop asks Yi for a next prompt, as the terminal does, when the thread has a
suggester model. It is asked a pause after the turn ends, on the wire's poll, and only while the
thread is shown and runs nothing. The line is drawn in the empty composer, greyed where the hint
sits:

- Return sends it, Space puts it in the box to edit, Esc or Backspace drops it, and any other
  key drops it and does what it does.
- Typing before it arrives drops the ask, and a box that already holds words when the turn
  ends wants none.
- When the server says why it cannot suggest, the chat says so once, as the terminal does.

On a thread with a rewriter model, the composer shows the terminal's rewrite control under the
box: off, short, medium or long, starting at the length the server names.

- ⌘I steps through the lengths, and a press picks one. The terminal's key is Alt-I, but Option-I
  types a dead key in a Mac text field, so it never reaches the composer.
- With a length on, Return has Yi rewrite the draft first (`_yi/rewrite`) and the box waits on
  it. The rewrite takes the box's place: Return sends it, Esc puts the typed words back, and
  Return then sends them as typed. A refusal says why and sends the draft as typed.
- A slash line, an empty box or a draft with attachments is sent at once, as in the terminal.
