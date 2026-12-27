---
version: 0.1505.0
issue: Closes #3005
shares: #2973 one word in desktop/crates/app/src/shell/view/scenes.rs, the phone keyboard's height made pub(crate) for a test, apart from that PR's session panels
shares: #2968 one word in desktop/crates/app/src/shell/view/scenes.rs, the phone keyboard's height made pub(crate) for a test, apart from that PR's scenes
cut: desktop/crates/panes/src/chat/orb.rs | const REST: f32 = 22.0; | at 22 points in depth shading the resting mark read as a stray grey label; the owner asked for it larger
ledger+: desktop app | the thought-orb hidden under a phone's keyboard asks for no frames, and its resting `Yi` mark is drawn at 36 points with dots 1.6 times wider (`shell::view::tests::touch::an_orb_the_keyboard_hides_asks_for_no_frames`, T0)
---
Two fixes to the orb above the phone composer. While the keyboard is up the orb was hidden but its loop kept stepping and asking for the next frame, for as long as an agent waited at an approval card; its per-window state now goes with it, so nothing asks for frames until the keyboard goes down. The resting `Yi` mark read as a stray grey label at 22 points, smaller than the reply text; it is now 36 points, its dots drawn 1.6 times wider; New chat's 48-point greeting mark keeps the orb's own weight.
