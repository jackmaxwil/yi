---
version: 0.1358.0
decisions: D825
issue: #2686
decision: a masked field is the secret's front door | a token could only enter by being pasted into the composer, where it showed while typed and stayed in scrollback, and nothing could list or remove a stored secret | drop `/secret`, the three verbs and the keychain load, and keep only paste-and-consent
growth: +393 src and test lines in this change; the field cost one glyph branch in the composer, and the verbs reuse the broker's own registry file and the runtime's one keychain path rather than a second store of their own.
raise: crate cli +113
raise: crate console +1
raise: crate permission +48
raise: crate runtime +180
raise: crate tui +61
raise: tests +154
raise: comments +7
cut: crates/cli/tests/ask_drive.rs | swap_command | the helper swapped the session file for a directory before the run had one, so the save never failed for the reason the test named; the run now starts, waits for its session file and swaps it under a live run
cut: crates/permission/src/decide.rs | outside_notice for a credential read | a credential read is denied in every mode, so the uncontained branch it described is unreachable and the notice would name a path that no longer exists
cut: crates/runtime/tests/permission_scope.rs | an_allowed_credential_read_runs_outside_and_says_so | it asserted the posture this change replaces; the test that replaces it asserts the deny, in yolo and outside it
shares: #2683 docs/YI_DESIGN.md is the same page and a different section: this branch writes the secret store's entry, #2683 writes the startup reading's, and neither hunk reads the other
shares: #2668 crates/tui/src/app/bridge.rs and crates/tui/src/lib.rs carry the colour work and the masked-composer message in different functions; docs/YI_DESIGN.md apart, the two never touch the same hunk
shares: #2666 a provider's key and a secret's custody are different values in the same files; crates/types/src/lib.rs exports both and crates/cli/tests/cli_surfaces.rs lists both surfaces, without either reading the other
shares: #2660 the CLI gains `secret` and `--tls-host` where #2660 adds a skills flag: args.rs, commands.rs, doctor.rs, main.rs, completions and the CLI reference each take a different row, and crates/runtime/src/tools.rs differs by the secret tool alone
---

`/secret <name>` opens the composer as a masked field: every character draws as `•`, Enter
hands the value to the broker and the keychain, Esc drops it. The value never reaches the
scrollback, the history, or the provider.

`yi secret add|list|rm` covers the same ground outside a session. `add` reads the value from
stdin (hidden when a terminal), writes the keychain item with the value on stdin and `-T`
pinning the binary, and records the host in the broker's registry; `list` prints names and
hosts; `rm` deletes both. A broker starting later loads the kept values from the keychain, so
a secret added outside a chat is spendable inside one.

Driven live in a headless TUI: `/secret github.token`, forty characters typed as dots, Enter,
then `saved github.token (40 chars) · wire to api.github.com · keychain`, and
`yi secret list` printing `github.token  wire · api.github.com`. A CLI run put the value on
the fake keychain's stdin and printed none of it.

The permission tests that assumed a store read runs outside are rewritten to the posture this
branch accepted: a credential read is denied in every mode, while a key that answers to
another name asks and stays contained.

Open red: `yi-permission decide::a_key_with_a_name_outside_the_stores_makes_every_command_ask`
asserts a hard-linked key denies, while `permission_scope::a_hard_linked_key_keeps_an_allowed_search_contained`
asks for the same tree. The ask is kept, because the call stays contained and the person can refuse it;
the deny would refuse every command in a project that happens to hold a link to a key.
