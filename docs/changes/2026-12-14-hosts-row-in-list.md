---
version: 0.1517.0
shares: #2943 it adds one `on_open_url` line to root.rs's app(); this branch changes only the narrow list's note in view()
shares: #3015 it changes the back row and Settings in root.rs and their tests; this branch changes only the narrow list's note and the under-the-notch check in `opened`
shares: #3018 it changes the composer and its tests; this branch changes only the narrow list's note in root.rs's view() and the under-the-notch check in `opened`
shares: #3024 it changes when the lock shuts; this branch changes only the narrow list's note in root.rs's view() and the under-the-notch check in `opened`
shares: #3025 it adds the push hooks to root.rs's app() and poll() and the test peer's push answers; this branch changes only the narrow list's note and the under-the-notch check
---
The phone's Hosts row heads the narrow thread list again, under the notch, as #2939 first had it. It was moved to New chat's header only while a long-press test, which then timed its hold by the wall clock, failed under load beside a note above the list; #3022 times that hold by frames and closed #3011, so the row is back above the list. New chat's header and the wide layout keep it too.
