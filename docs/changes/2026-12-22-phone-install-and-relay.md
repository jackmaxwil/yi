---
version: 0.1566.0
issue: #3045
shares: #3141 a permission word and a console setting there, whether the server waits at the relay here; the lines merge cleanly
shares: #3137 a console setting there, whether the server waits at the relay here; the lines merge cleanly
shares: #3136 a permission word there, whether the server waits at the relay here; the lines merge cleanly
shares: #3123 this change replaces it: the entitlements come from two system tools, with no helper script
shares: #2823 one sentence of the pairing skill changes here; it adds a section above it
raise: tests +26, comments +2, crate cli +3
ledger~: daemon (ACP-router supervisor + worker/root) | `yi serve --relay` waits at the relay under its host key's rendezvous id | `yi serve --relay`, or any start of a host that has a paired device (`host_pair::a_host_with_a_paired_device_waits_at_the_relay_without_the_flag`), waits at the relay under its host key's rendezvous id
---
A host with a paired device now waits at its relay however its server was started. The console
and Yi Desktop start `yi serve` without `--relay`, so every restart of the Mac's server cut a
paired phone off until someone started it by hand with the flag.

`just ios-device` signs the phone app with the entitlements its provisioning profile grants,
read by `security` and `plutil`, and both phone recipes give the app its icon. The first signed
build installed and launched on an iPhone on 2026-12-22.
