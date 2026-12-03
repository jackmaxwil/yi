---
version: 0.1243.0
issue: Refs #2546
---
The queue's shadow run no longer reports a landing as a difference. On the first night the shadow ran, the one tick that landed a pull request read `differed` on `refs/heads/main`: the live tick and the program each built the same record commit seconds apart, and the two shas were compared as text. A sha pushed to main is now compared by its tree and message, as a candidate's already was.
