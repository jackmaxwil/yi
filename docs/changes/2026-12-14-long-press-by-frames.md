---
version: 0.1511.0
issue: Closes #3011
shares: #3015 it moves the phone's narrow-view tests in root/tests.rs; this branch changes only the long-press test's hold loop
shares: #3018 it adds composer tests to root/tests.rs; this branch changes only the long-press test's hold loop
shares: #3019 it adds terminal tests to root/tests.rs; this branch changes only the long-press test's hold loop
---
The phone's long-press test holds its finger for a fixed number of frames, not for wall-clock
time, so a loaded machine that draws fewer frames no longer turns the hold into a tap.
