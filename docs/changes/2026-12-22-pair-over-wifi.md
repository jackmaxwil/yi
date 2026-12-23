---
version: 0.1571.0
issue: Refs #3045
cut: none desktop/crates/phone/src/link.rs
---

A phone pairs with a Mac on its own Wi-Fi the first time. It tries every address a host's name
gives, where it stopped at the first, and a pairing keeps trying for 15 seconds while iOS asks
whether Yi may use the local network, since every connect fails at once until the person answers.
When that runs out, the error says to check the Wi-Fi and the Local Network switch.
