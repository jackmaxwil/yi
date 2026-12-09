---
issue: Closes #2833
growth: +0 net across crates; the constants move from the acp crate into yi-types
raise: crate types +67
shares: #2822 this branch stands on its branch and edits pair.rs and relay.rs, which it adds
shares: #2817 the pair.rs this edits is the one it adds, below #2822
---
The pairing channel's protocol constants (Noise pattern names, prologues, HKDF labels, the frame cap and tag size, the open and verdict bytes, the relay's join line and answer words) and the pure host rendezvous id now live in `yi_types::pairing_wire`, where a second client reads them without the tokio code in the acp crate. The acp crate holds no copy of them.
