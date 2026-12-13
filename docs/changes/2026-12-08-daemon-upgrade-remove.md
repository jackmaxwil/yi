---
version: 0.1409.0
issue: Closes #2770
shares: #2809 it adds `yi-host` beside `yi update` (its own `update::host` module) and the same `hosts` key and verb rows #2806 adds; this stack adds the `daemon` verb's words in crates/cli/src/host.rs, a different file
shares: #2808 a different test module line in integration.rs
shares: #2810 a different test module line in integration.rs
shares: #2811 the version handshake adds its own verb rows and completions and names `yi daemon upgrade` as the fix for a skewed daemon; this adds that verb
raise: comments +4, crate cli +63, tests +129
ledger+: daemon on another host | ; `yi daemon upgrade <name>` sends the laptop's version and hands the host's running server over through `yi worker replace`, which waits for a session mid-turn and names it (`daemon_send::an_upgrade_waits_for_a_running_turn_then_the_host_moves_onto_the_sent_build`, T2), and `yi daemon remove <name>` stops the service, forgets the host and names every session file and box it leaves, deleting none (`daemon_send::remove_stops_the_service_forgets_the_host_and_names_every_file_it_leaves`, T2)
---
A daemon placed with `yi daemon send` gets two more words. `yi daemon upgrade <name>` installs this laptop's version on the host (or `--binary <path>`) and asks the running server to move onto it with the existing hand-over: a session in the middle of a turn holds the move, the rows name each one, and the server moves by itself once they finish; a host already on this version with its service running reports and changes nothing, and a stopped service is started again. `yi daemon remove <name>` stops and removes the user service, removes `hosts.<name>` from config.json, and lists every session file and box it leaves on the machine; it deletes none of them and leaves the installed binary.
