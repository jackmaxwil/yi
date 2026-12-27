---
version: 0.1390.0
issue: Closes #2760
raise: tests +351
shares: #2807 this adds only `mod second_machine;` to the integration test list
shares: #2806 this adds only `mod second_machine;` to the integration test list
shares: #2804 this adds only `mod second_machine;` to the integration test list
shares: #2802 this adds only `mod second_machine;` to the integration test list
shares: #2782 this adds only `mod second_machine;` to the integration test list
shares: #2778 this adds only `mod second_machine;` to the integration test list
shares: #2736 this adds only `mod second_machine;` to the integration test list
shares: #2688 this adds only `mod second_machine;` to the integration test list
shares: #2780 it edits `package-musl`; this splits `linux-yi` out of `yi-term`, another recipe
---
The remote-hosts design's first stage now has a measurement anyone can rerun: `just second-machine` builds a static Linux yi and a small Alpine image running sshd, starts one container as the second machine, runs `yi serve` there, joins it through an OpenSSH forward of the daemon's socket, and prints the design's transport numbers: first attach, prompt acknowledgement, reconnect to the first replayed frame, a full replay, and a prompt typed during that replay. The same journey runs under `just journeys`, where it says SKIP and why when the image or the Linux binary is missing. It found that a prompt typed while a reconnecting client replays its history waits for the whole replay, and that a remote home accepts a session for a directory it does not have.
