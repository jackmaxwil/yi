---
version: 0.1639.0
issue: Closes #3293
raise: crate types +14
raise: crate console +28
raise: tests +72
---
**Lines are added to the chat as the files read now.** After a replace or a put back, the Search pane still shows the lines as they read before until they are found again, and Add to chat took those: a press right after "Put back 5 in 3 files" wrote `assert_eq!(sent, UPLOAD_LIMIT);` into the chat while the file said `LIMIT`. Nothing is added until the lines are found again. The terminal says so and shows the key once they are, and the Mac and the phone show the button then. The search test pressed the key in that moment on a loaded machine; it now waits for the key to be offered.
