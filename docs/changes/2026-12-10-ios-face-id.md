---
version: 0.1462.0
issue: Closes #2849
shares: #2869 the lock wraps the phone's root view and poll, and `just ios-sim` gains the Info.plist both change
shares: #2867 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2864 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2863 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2862 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2858 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2884 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
---
The phone app is locked behind the system's own face check. It shuts when the app opens and
whenever it stops being active (Rune reports iOS's inactive state as window focus), so the app
switcher's picture is the lock and not the open conversation. It asks once the app is shown and
active again. Until a face or the passcode passes, the window shows only "Yi is locked": no thread,
no composer, no approval card and no command box can be reached, so nothing can be typed, pressed
or sent. Reading after the app was away needs the check too.

- A check that does not pass keeps the lock up and says why, with an Unlock row that asks again.
  This includes a cancelled check, a failed one, a phone with no passcode, and a check the toolkit
  cannot make. One check is up at a time: a second Unlock, or a return before the system has
  answered the check from before, waits for that answer, and a late answer from before the app went
  away changes nothing. The check's own sheet makes the app inactive and does not undo it.
- The words typed into the composer before the app went away are still there once it opens,
  and nothing was sent while it was shut.
- Rune's `Tx::request_user_presence` answers `Unavailable` on iOS at Desktop's pinned revision, so
  the app stayed locked on iOS until the toolkit patch for #2849 was pinned. Desktop's pin now
  names the fork commit that backs the call with LocalAuthentication.
- `just ios-sim` builds the bundle unsigned, adds `NSFaceIDUsageDescription` to the Info.plist
  Rune's bundler writes, signs it ad hoc and installs and starts it on the booted simulator.
