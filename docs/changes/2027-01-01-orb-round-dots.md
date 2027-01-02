---
version: 0.1665.0
issue: Closes #3333
---
**The orb is drawn smooth on the Mac and the phone.** Its dots are a few pixels wide, and the drawing
library rounded every edge to whole pixels, so they came out as squares and slabs and the orb looked like a
small picture blown up. Its dots, moving and at rest, now keep their place and size and are drawn round.
