---
version: 0.1463.0
issue: Closes #2829
cut: desktop/crates/ui/src/theme/scale.rs | pub const SPACE_2: f32 = 2.0; | the spacing ladder had no reader anywhere in the workspace, so a touch window had nothing of it to grow
---
Yi Desktop's tokens gain `Tokens::touch(scale)`: the loaded theme with 44-point rows, a 49-point bar,
22-point lines and the type ramp raised to a 16-point body, all times the system's text scale and
never below those sizes. It is a function over the existing token names, not a second set. The
thread list takes its row height from the window that draws it: the Mac sidebar passes its fixed 20
points, as before, and a touch window passes `space.row`. The Mac keeps its constants because a
theme's density also sets `space.row`, so reading the token there would have made the Mac's
sidebar follow Dense and Roomy where it never did. The `shell/thread-list` scene, the list alone at
390 by 844, now draws with touch tokens, and a test holds that nothing a finger can hit in it is
under 44 points on its short side; every other scene renders as before.
