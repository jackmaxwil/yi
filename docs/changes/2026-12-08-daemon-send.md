---
version: 0.1404.0
decisions: D855
issue: Closes #2769
cut: none crates/cli/src/update.rs
shares: #2806 both add the `hosts` key and a `daemon` verb: HostConfig merges as the union of fields (`tailnet` there, `hostKey` and `remoteUser` here), and the one `daemon` row routes send/status/upgrade/remove here and `adopt` there
shares: #2804 it adds a login verb beside this daemon verb in the cli; neither touches the other's code
shares: #2802 remote attach adds `yi attach` and `--on`; this adds `yi daemon`, a separate verb row, completion line and main.rs early hook
shares: #2800 it frees main.rs lines; this one keeps main.rs at its cap by folding the early hooks into one line
shares: #2799 it adds a per-session box host; this adds the `hosts` config key that both read, spelled as #2748 spells it
shares: #2782 a different test module line in integration.rs
shares: #2778 a different verb row and test module line
shares: #2748 `hosts.<name>.ssh` is spelled as #2748 spells it, so the two merge to one key; this adds `hostKey` and `remoteUser`
shares: #2741 this moves `yi update`'s verify steps into one shared function, unchanged; #2741 adds console words around update
shares: #2740 one rendered settings row in config.md
shares: #2736 a different config path; this adds an optional key
shares: #2729 one config key and settings row each, in different places
shares: #2726 main.rs lines in different functions
shares: #2688 each adds its own verb row, completions and flags
shares: #2660 each adds its own config key, settings row and verb row
shares: #2656 one rendered settings row each
raise: comments +12, tests +217, crate cli +408, crate types +2
growth: +417 one new verb, `yi daemon send|status` (crates/cli/src/host.rs, its remote shell scripts held as constants), the tagged-release fetch for another target beside `yi update`'s, and the `hosts` config key with its settings row; weighed for deletion: a second copy of the release digest, signature and unpack steps (not added: `yi update` and send share one `verified`), `scp` and `ssh-keyscan` beside `ssh` (not added: the binary rides one ssh's stdin and `ssh -v` names the key its own connection was checked against), a laptop file of host identities (not added: two optional keys in the host entry they describe), and a new toolchain verb (not added: `yi doctor --fix` builds it)
decision: `yi daemon send <user@host> --name NAME` places a daemon on a machine over the user's own ssh: it copies the laptop's verified release binary (or `--binary PATH`) to `~/.local/bin/yi`, starts it as a user service (systemd `yi.service`, launchd `yi.daemon`), and records `hosts.NAME` with the ssh destination, the host key the connection presented and the remote user; that pair is the machine, a rerun against it only reports, and a name never moves to another pair | design §7.1-7.2 of the hosts revision 2: SSH is the transport and the trust, so nothing but the executable travels and the host needs no forge access; the host key is read from the very connection that ssh checked, not from a second scan | reversible by deleting `crates/cli/src/host.rs` and the `hosts` config key
ledger=: daemon on another host | 17.2 | core | H | M | `yi daemon send <user@host> --name <name>` installs the laptop's verified release (or `--binary`) at `~/.local/bin/yi` over the user's own ssh, starts it as a user service, records `hosts.<name>` by the host key and remote user that connection presented, reports and changes nothing on a rerun, refuses a name that now answers with another key, names the root command where the service would stop at logout, and copies no laptop secret (`daemon_send::a_send_installs_starts_and_records_and_a_rerun_changes_nothing`, T2)
---
`yi daemon send <user@host> --name <name>` puts a Yi daemon on a machine the user reaches over ssh. It connects with the user's own ssh setup in batch mode with agent and X11 forwarding off, reads the host key the server presented, installs the laptop's own release for the host's system and processor (fetched and signature-checked on the laptop, so the host needs no access to the forge), starts `~/.local/bin/yi serve` as a user service, checks it is running from a second connection, and records `hosts.<name>` in `~/.yi/config.json` with the destination, the host key and the remote user. It then starts the Python toolchain build on the host in the background. A development build is refused unless `--binary <path>` names one. A rerun against the same host key and user reports the daemon's state and changes nothing; the same name answering with another key is refused, naming both. Where the host keeps a user service only while the user is logged in, the row says so and names the one command that needs root, which Yi does not run. `yi daemon status <name>` prints the same state rows.
