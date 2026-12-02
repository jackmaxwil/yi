---
version: 0.1221.0
issue: Refs #2470
---
A refused SDK upload now says why. Two tagged runs of `yi-sdk-v0.1.0` ended on a bare `HTTP Error 401: Unauthorized`, which cannot tell a token the forge does not know from one it knows but that may not write packages. The release job now prints the forge's own words for the refusal and, for a 401 or 403, asks the forge who the token is and says which of the two it is. The token is scrubbed from everything printed: asked about a token it does not know, this forge answers with the token's own text.
