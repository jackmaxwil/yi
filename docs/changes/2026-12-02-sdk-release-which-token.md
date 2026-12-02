---
version: 0.1222.0
issue: Refs #2470
---
A refused SDK upload also says which token was sent and what it looks like, never its text. The release job falls back to the job's own token when the `SDK_PACKAGES_TOKEN` secret is empty, and the forge's answer to either is the same `access token does not exist`, so a run could not tell a wrong secret from one that never reached the job. The refusal now names the secret or the fallback and gives the token's length and whether it is the 40 hex characters a forge token is.
