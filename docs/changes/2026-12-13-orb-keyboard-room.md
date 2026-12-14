---
version: 0.1500.0
issue: Closes #3003
shares: #2988 one sentence on the orb's keyboard rule in desktop/docs/architecture.md, apart from that PR's start screen
ledger+: desktop app | while a phone's keyboard is up the thought-orb is not drawn, so the transcript keeps the row it gives back above the keyboard and any card (`shell::view::tests::touch::with_the_keyboard_up_the_transcript_keeps_room`, T0)
---
On a phone with the keyboard up, the orb, an approval card and the composer filled every point between the top row and the bar, and the transcript was drawn 0 points tall. While the keyboard is up the orb now gives its row back and the transcript keeps 55 points. Collapsing to the 22-point resting mark was weighed and lost: it would have left about 21 points.
