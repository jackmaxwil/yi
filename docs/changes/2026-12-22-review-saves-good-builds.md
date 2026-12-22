---
issue: Closes #3162
---
A review job that fails no longer saves its build for later rounds. A round that ended while yi was still compiling saved half a build, and every later round on that runner restored it and died before it read anything. A round that fails now leaves the last good save in place.
