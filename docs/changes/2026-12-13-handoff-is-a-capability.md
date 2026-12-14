---
raise: crate runtime +160, tests +82, comments +3
growth: +124 the capability table and the demotion that spends a hand-off flag on a plain command; weighed filtering per mode and keeping the flag as data, and the table reads the command while the permission mode never enters it
---

A hand-off is for a command only the user's hands can finish: an editor, a pager, a login
prompt, or a secret they hold. A script, a build, a test, a network call and an install are run,
yolo or not; asking for a hand-off on one of those spends the flag and says so in the result, so
the model does not tell the user to press Enter for work that already happened. The class is read
from the command text, never the permission mode, so Ask, Auto and Yolo offer the same hand-offs.
The yolo mode fragment now says what the broker does: no prompts and no sandbox, while a wall, a
write scope, a deny, a rule and a catastrophic target still refuse.
