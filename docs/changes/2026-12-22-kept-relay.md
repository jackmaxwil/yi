---
version: 0.1585.0
decisions: D923
issue: Closes #3170
cut: none crates/cli/src/shells/hosts.rs
shares: #3135 its own lines there, one option and the line that starts the kept relay here; they merge cleanly
shares: #3132 its own lines there, one option and the line that starts the kept relay here; they merge cleanly
shares: #3130 its own lines there, one option and the line that starts the kept relay here; they merge cleanly
shares: #3134 a setting of its own there, `relay.listen` here; they merge cleanly
raise: tests +116, comments +11, crate acp +124, crate cli +24, crate types +2
decision: A server given `relay.listen` keeps `yi relay` at that address as a child process started from the installed file, and starts it again when that file is replaced; it also waits at `relay.url` without `--relay` | a relay started by hand stayed on a replaced file, whose connections the macOS firewall accepts and whose bytes it drops; one inside the server would do the same for as long as a session holds the server on the old build | delete `relay/keep.rs` and the setting; `yi relay` run by hand is unchanged
ledger~: daemon (ACP-router supervisor + worker/root) | `yi daemon status` prints its one row ( | `yi daemon status` prints its one row, and one more when the relay this machine keeps at `relay.listen` answers no other device; that relay is the server's child, started again within seconds of an update from the new file and gone with the server (`host_pair::a_server_keeps_its_relay_on_the_installed_file_and_takes_it_down_with_itself`, `relay::keep::tests::a_relay_that_takes_a_connection_and_never_answers_is_not_called_reachable`) (
shares: #3172 the noclip mode adds its own launch flag beside the relay's start; no line is common
shares: #3141 each adds its own settings key and reads it at start; no line is common
shares: #3137 each adds its own settings key and its row in the reference; no line is common
shares: #2823 the pairing words it edits are other sentences of the same skill
---
A machine can run its own relay with nothing started by hand: with `relay.listen` set, its server
keeps `yi relay` there, moves it to the new file within seconds of an update, and takes it down when
it stops. An iPhone could not pair on 2026-12-22 because the relay had been started before an update:
the macOS firewall took the phone's connections and dropped every byte, and `yi daemon status` still
said the relay was waiting. Status now asks from the machine's own network address and names the
failure.
