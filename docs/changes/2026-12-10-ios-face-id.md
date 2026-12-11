---
issue: Closes #2849
shares: #2869 the lock wraps the phone's root view and poll, and `just ios-sim` gains the Info.plist both change
shares: #2867 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2864 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2863 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2862 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2858 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
shares: #2884 the lock wraps the phone's one root view and its poll, and its tests drive the app the phone root tests drive
---
The phone app is locked behind the system's own face check. It asks when it opens and again each
time it comes back from the background. Until a face or the passcode passes, the window shows only
"Yi is locked": no thread, no composer, no approval card and no command box can be reached, so
nothing can be typed, pressed or sent. Reading after the app was away needs the check too.

- A check that does not pass keeps the lock up and says why, with an Unlock row that asks again.
  This includes a cancelled check, a failed one, a phone with no passcode, and a check the toolkit
  cannot make. A late answer to a check from before the app went away changes nothing.
- The words typed into the composer before the app went away are still there once it opens,
  and nothing was sent while it was shut.
- Rune's `Tx::request_user_presence` answers `Unavailable` on iOS at Desktop's pinned revision, so
  the app stays locked on iOS until the toolkit patch for #2849 is pinned. That patch backs the
  call with LocalAuthentication; the owner moves the pin.
- `crates/phone/Info.plist` is the phone bundle's Info.plist, with `NSFaceIDUsageDescription`, and
  `just ios-sim` passes it to Rune's bundler.
