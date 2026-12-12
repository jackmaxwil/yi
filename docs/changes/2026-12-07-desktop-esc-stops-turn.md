---
version: 0.1365.0
issue: Refs #2789
ledger+: desktop app | Esc in a chat's composer while its turn runs says "Esc again stops the turn" and a second Esc in the same turn stops it, any other key forgetting the first, as Esc Esc does in the terminal; with the box empty an Esc still answers a waiting ask's card first (`shell::view::tests::stop::one_esc_says_a_second_stops_the_turn_and_the_second_does`, the `chat/esc-once` scene, T0)
---
Yi Desktop had no key that stops a running turn: only the Stop button under the pointer, while the terminal stops one with Esc Esc. Now the first Esc in a chat's composer while its turn runs shows "Esc again stops the turn" over the box, and a second Esc in that same turn stops it. Typing anything else forgets the first Esc, and a turn that ends forgets it too, so a stray Esc never stops the next turn. When the box is empty and an ask's card waits, Esc is still the card's Deny, as before.
