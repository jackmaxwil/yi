# Troubleshooting

```bash
yi doctor                    # check the install and session files; --fix repairs
yi debug info                # version, platform, terminal, daemon
yi debug config              # what Yi read from ~/.yi/config.json, secrets redacted
yi debug paths               # every file and directory Yi reads or writes
```

## A model call fails

| you see | it means | do |
|---|---|---|
| `no credential for provider X (run: yi login X)` | nothing is stored for that provider | run the command it names |
| `token expired; run: yi login X` | the refresh token is gone | sign in again |
| `no credential for provider X (set providers.X.apiKeyEnv in config.json)` | a custom provider has no key | name the key's variable in its config |

## The config is refused

`unknown field "x", expected one of ...` names the key and the ones that exist at that level. The
config is strict on purpose, so a typo fails loudly. [Configuration](../reference/config.md) lists
every key.

## A command is refused

`yi gate "<command>"` says whether a command would run, and why. With no one to ask, as in
`yi ask`, a denied call names the exact `permissions.allow` entry that would let it run. `.git` and
credential stores are refused in every mode.

## Work will not start

- **`the host has no room for another session`**: children and lanes are admitted while the machine
  has load, memory and disk room. Wait for a child to finish, or reap one.
- **A kernel waits for a slot**: only when `node.slots` sets a limit. Unset it to remove the limit.
- **The kernel will not build**: it needs a Python from 3.11 to 3.14, or uv, which Yi downloads
  when it finds neither.

## A local model will not serve

See [Run models locally](local-models.md#when-it-fails).

## The console

- **It says the daemon is from an older build**: open the palette (`⌥/`), run `stop the daemon and
  quit`, then run `yi` again.
- **Ctrl+C twice** closes the console and leaves the daemon and its sessions running.

## Stopping yi

- `yi kill` stops the daemon on this machine and every session it serves. `yi kill --force`
  takes its workers out at once, without waiting for them to settle.
- `yi kill <session id or name>` stops one session and frees its lane. `yi kill --turn <session>`
  cancels only the turn. `yi stop` is the same as `yi kill`.
- `yi ps` (also `yi status`) lists what is running, the daemon, its sessions, held or leftover
  lanes and active watchers, and prints the command that stops each row.
- `yi quit` and `yi exit` are not commands. They answer one line naming `yi kill`.
- SIGTERM or SIGINT to `yi serve` (`pkill -f "yi serve"`) stops it on the same graceful path as
  `yi kill`; SIGHUP does too, but leaves clients free to start it again. A signal to `yi ask`,
  `yi rpc`, `yi tui` or the console ends its running command, gives the terminal back and exits 128
  plus the signal's number. In the console, Ctrl+C twice only detaches, and Esc cancels a turn.

## Still stuck

`yi stats` shows the tools and tokens of a session, and `yi sessions` lists them. Session files are
plain JSONL ([Session files](sessions.md)), so the last lines of one say what it was doing.
