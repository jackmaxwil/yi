---
version: 0.1535.0
issue: Closes #3048
raise: crate runtime +57
raise: tests +25
raise: comments +6
ledger+: desktop app | a phone's Daemons panel leads with the Yi daemon serving it, whether or not launchd started it (`client_read::every_role_reads_through_its_own_wall_or_refuses_by_name`, T0)
---
A host's `service://yi` list, which a phone's Daemons panel reads, now leads with the Yi daemon
serving the read, in `launchctl list`'s own columns. It listed only launchd jobs labelled
`com.yi.*` or `yi.*`, so a `yi serve` started any other way left the panel saying no services
were listed while that daemon was serving the phone.
