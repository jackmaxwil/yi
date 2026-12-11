---
version: 0.1417.0
issue: Closes #2871
---
The Desktop lane is green again on Linux. The top-bar tests expect Rune's held window drag on Linux: a press on the bar's free part asks nothing until the pointer moves 8 points, then drags, as Rune's own shell tests do since its upstream change made Wayland and X11 double clicks work. macOS and Windows still drag on the press. The Hosts pane joins the table of pane states, so it has empty, loading, offline and error scenes like every other pane, with the hosts source's own failure, "HOME is not set". The box job had been red on every pull request since Desktop moved onto that Rune in #2791, and the desktop gate since the Hosts pane landed in #2748 without its state scenes.
