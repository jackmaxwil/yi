---
issue: Closes #2871
---
The Desktop top-bar tests expect Rune's held window drag on Linux: a press on the bar's free part asks nothing until the pointer moves 8 points, then drags, as Rune's own shell tests do since its upstream change made Wayland and X11 double clicks work. macOS and Windows still drag on the press. The box job had been red on every pull request since Desktop moved onto that Rune in #2791.
