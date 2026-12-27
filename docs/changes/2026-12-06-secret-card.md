---
version: 0.1359.0
decisions: D826
issue: #2686
decision: a secret is entered into its own card, not the chat composer | the composer flag left the value in prompt history and in scope of the rewriter, spelling assist and the external editor, while a dim notice line was the only sign that the field existed, and an invalid name could reach the placeholder and keychain | delete the card, restore `Composer::set_masked` and the `/secret` notice line, and keep only the CLI verbs
ledger=: secret store | 7, 8 | core | H | M | the model writes `{{secret:name}}` while the value stays in a `yi __broker` process, filled into a loopback route's header or a contained command after a consent row, and kept in the keychain with no read-back; `/secret <name>` and `yi secret add` share one `SecretName` grammar, the TUI and `yi console` draw the same card with its destination before Enter, grouped dots, a Tab peek and a typed green or red outcome, and a cancelled value never leaves the card (`secret_field::a_secret_is_kept_once_and_never_sent_as_text`, `secret_field::a_secret_never_comes_back_from_prompt_history`, T0)
growth: +551 src and test lines in this change; the `RequestKind` enum moved out of a console file past its ceiling rather than growing it, the composer mask branch and the three secret methods were deleted, and the card reuses `BottomView` instead of adding a second input surface.
raise: crate acp +16
raise: crate cli +10
raise: crate console +26
raise: crate runtime +2
raise: crate tui +372
raise: crate types +51
raise: tests +433
cut: none crates/tui/src/composer.rs
cut: none crates/tui/src/app.rs
cut: none crates/console/src/app.rs
---

`/secret <name>` now opens a bordered card that owns its keys. It shows the name, the
destination host and custody before anything is stored, grouped dots with a live count, a Tab
peek that never writes the value to the transcript, and an explicit Keep or Cancel row. Enter
sends one typed `Command::KeepSecret` carrying a `SecretName` and a zeroizing `SecretValue`;
the answer comes back as a typed `Reply::SecretOutcome`, so success draws one green row and a
failed keychain write draws a red one inside the card with the value still there for a retry.
Escape writes nothing.

`SecretName::parse` is shared by `/secret`, `keep_secret`, `yi secret add` and `yi secret rm`.
It refuses whitespace, path separators, `..`, template braces and names that are not flat, so
a name cannot inject into a placeholder or walk out of the registry.

The two leaks are closed by construction: with a bottom view open, `handle_terminal_event`
routes every key to the view, so the value never reaches `Composer::history`, a
`Command::Rewrite`, the spelling assistant or `editor::draft_file`. The tests in
`crates/tui/tests/secret_field.rs` cover each of those paths and are red against the composer
flag. Plaintext appears in no frame, and the composer's undo and recall paths hold nothing.

The console gets the same card because its chat panes render the same `yi_tui::App`.
`Command::KeepSecret` now travels as `_yi/secret` over ACP and the typed outcome fans back to
the session's panes, so both clients can keep a value. The desktop app has no secret code yet.
