---
version: 0.1357.0
decisions: D823, D824
issue: #2686
decision: yolo keeps the sandbox | containment travelled through the same decision the mode answered, so --yolo ran every child outside it and a credential store read returned the file, measured with the built binary | restore the early return in allowed_outcome and drop the store deny in decide
decision: secrets live in a broker process | a value must not sit on disk where a yolo command can read it, nor in the agent's heap; the broker alone holds, masks and spends it | remove the __broker process and return to file-backed secrets
ledger~: permission modes/rules/holds, deterministic auto | `Auto` is the default; commands are classified per segment; | `Auto` is the default; commands are classified per segment; `--yolo` runs without prompts but inside the sandbox, refusing what the sandbox would have to ask about; a credential store is denied in every mode;
growth: +1329 src lines since the fork; the added broker, secret types, capture, TLS builder and provider, and their tests were weighed for deletion by splitting prompt, secret, and adapter methods into separate modules rather than enlarging existing files.
raise: tests +430
raise: crate permission +12
raise: crate cli +34
raise: crate mcp-cli +1
raise: crate oauth +58
raise: crate runtime +1007
raise: crate session +52
raise: crate tools +56
raise: crate types +125
---

Yolo turned off prompts and, with them, the sandbox: containment travelled through the same decision the mode
answered, so `Decision::Allow` from yolo returned `Containment::Uncontained`. Measured with the built binary
under `--yolo`, `ls -d ~/.ssh` listed a protected store and `cat ~/.yi/providers/tokens/...` returned the
file; the same commands in the default mode were refused.

Containment is now a property of the call, not a verdict the mode can answer. The yolo early return in
`allowed_outcome` is gone, and where the sandbox would have to ask, yolo refuses instead and names the reason,
because there is nobody to ask. A credential read is refused in `decide()` in every mode, before the mode
fallback, with `*.pub`, `known_hosts` and `config` spared so an ssh workflow still reads them where the call
may run outside the sandbox.

The session ledger and the directory holding it are created readable by their owner alone, and a file already
on disk with looser bits is tightened when it is next appended to.

Auto's description no longer tells the model that redirection, `sh -c`, `xargs` and shell expansion ask: the
ladder contains them (`safety.rs:650`, `:695`), and only a destructive command or one that must reach the
network asks.

TLS now has one shared builder in `oauth::tls`, used by the provider, OAuth, MCP, Cursor and release-download
legs. MCP's bare agent honours the proxy environment, with a test that proves the request goes through it.

The `aws-lc-rs` provider is in the dependency rows and in `oauth::tls`, with the measured size row:
`12080800` bytes and `1.93 ms` startup. `yi doctor --tls-host <host>` prints the negotiated key exchange;
Cloudflare and Google report `X25519MLKEM768`, GitHub reports `X25519`.

Secrets are held by a separate `yi __broker` process. It owns the registry, never returns a value, masks tool
results, fills and spawns for box custody, and forwards wire requests on loopback. A pasted token is captured
before the provider sees it, replaced by `{{secret:name}}`, and only becomes spendable through an explicit
consent row. Wire grants bind host, method and path prefix and inject the header at the proxy, never in the
child's argv. Box custody uses the broker's sandboxed spawn. Persistence writes the OS keychain item with the
value on stdin and `-T`, never in argv.

The session's secret methods moved to `session/secrets.rs`, prompt and reset methods to `session/prompting.rs`,
adapter builder options to `tools/options.rs`, and secret masking and spawn handling to `tools/secret.rs`, to
stay under the per-file ceilings.

Seen red: `sandbox_seam::yolo_still_runs_uncontained` was the old contract in code and now asserts the opposite
(`yolo_runs_contained_and_refuses_a_write_outside`); `decide::a_credential_read_is_named_before_it_happens`
and the hardlink-alias case asserted an ask and now assert the deny; `session::owner_only` fails against the
old writer on both the directory and the file; `secret_wire` refused to connect before the scheme fix and now
passes on loopback.

Known and named: under `--yolo` a spared store file is still refused, because the profile denies the whole
store subtree and the mode refuses to run outside it, so the spare is observable in ask and auto where an
allowed read may run outside. The eval harnesses run under `--yolo` and write inside their own workspace; a
harness that needs a path outside will need an explicit widen.

Not taken: auto mode already allows what the sandbox holds. `safety::verdict` returns `Contain` for a command
it cannot read (`safety.rs:650`, `:695`) and `decide` passes that through as an allowed, contained call
(`decide.rs:295`); the only asks left are destructive verbs and network egress (`safety.rs:665`, `:672`).
Converting those was tried and reverted: `acp_host::a_clients_command_is_asked_about_and_a_rejection_arms_nothing`
holds the contract that `rm` asks, and it caught the attempt.
