---
version: 0.1533.0
decisions: D897
issue: Closes #3042
cut: desktop/crates/phone/src/root/lock.rs | UserPresenceError::NotEnrolled => "Set a passcode on this phone to use Yi.".to_owned(), | a phone with no passcode or face now opens Yi, so nothing asks it to set one
decision: a simulator build starts with the phone's lock off, and a phone with no passcode or face opens Yi | a simulator can present no face, so every launch waited on a Face ID sheet until it timed out, and a phone with no security of its own was locked out for good | set the phone.lock default to true for every build
ledger+: desktop app | a phone's Face ID lock is a Settings toggle, off on a simulator build; a phone with no passcode or face opens Yi; the check takes the passcode for a face; a failed or timed-out check is asked once more on coming back (`root::tests::a_lock_turned_off_in_settings_opens_straight_in`, `root::tests::a_phone_with_no_passcode_opens_yi`, `root::tests::a_failed_check_is_asked_again_once_on_coming_back`, T0)
---
The phone's Face ID lock no longer stands in the way where it cannot work. A simulator build
starts with the lock off; Settings, Security, Face ID lock turns it on to test the flow there.
A phone with no passcode and no face enrolled opens Yi rather than locking it out. The check
lets the passcode stand in for a face. After a check times out or fails, Unlock is a filled
button, and Yi asks once more by itself when it comes back to the foreground.
