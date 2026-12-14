---
version: 0.1456.0
issue: Closes #2833
growth: +248 acp, the recorded-exchange replay test and its test seam (about 230 lines); weighed for deletion: a copy of the constants in the phone crate (refused, the two would drift) and a replay test in tests/ (refused, it needs the private key and code seams)
raise: crate types +65, crate acp +248, tests +48, comments +7
shares: #2822 this branch stands on its branch and edits pair.rs and relay.rs, which it adds
shares: #2817 the pair.rs this edits is the one it adds, below #2822
---
The pairing channel's protocol constants (Noise pattern names, prologues, HKDF labels, the frame cap and tag size, the open and verdict bytes, the relay's join line and answer words) and the pure host rendezvous id now live in `yi_types::pairing_wire`, where a second client reads them without the tokio code in the acp crate. The acp crate holds no copy of them.

`crates/types/tests/fixtures/pairing-channel-v1.json` records one pairing and one connect between fixed test keys and a fixed code, written by the acp channel code with its ephemeral keys fixed: the hex of every frame each side sent, in order, and every input to reproduce them (keys, code, ephemeral keys, the HKDF psk and rendezvous id, which a second implementation can derive itself). `pair::replay` runs the channel against it byte for byte; the phone's client decrypts the same file with its own code.
