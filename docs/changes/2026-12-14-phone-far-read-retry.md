---
version: 0.1534.0
issue: Closes #3053
shares: #3050 both edit the far source and its tests in separate hunks: this one Host::call, that one the panels it serves
ledger+: desktop app | a phone's far read (Changes, Files, Logs, Containers, Daemons) that the host answers past the deadline is asked once more before the panel says it failed (`start::far::tests::a_diff_the_host_answered_late_is_asked_again`, T0)
---
A phone's panels no longer fail on a host that is still starting. Right after the daemon
restarted, the first read of a chat's changes waited on the session's worker coming up, passed
the 30-second deadline, and Changes said the server did not answer in time until the chat was
opened again. A read that times out is now asked once more before the panel says so.
