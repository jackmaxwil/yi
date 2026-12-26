# Upload limits are live

Each API key can now start **30 uploads a minute**. Past that, the server answers `429` and says *when to try again*.

## What changed

- **Limit per key:** counted in `src/limits.rs`, so two people behind one address no longer share a limit.
- **Clear errors:** the answer carries `Retry-After`, and the app shows the wait.
  - The web app counts down.
  - The command line prints one line and waits.
- **Nothing to migrate.** Old keys keep working.

### How it was checked

1. Sent 31 uploads in a minute with one key; the last was refused.
2. Sent the same from two keys; none was refused.
3. Ran the full test suite: **412 passed**, 0 failed.

#### One thing to know

A restart clears the counts, so a key could briefly get up to twice its limit.

> The limit is a guard against runaway scripts, not a quota.

| Key type | Uploads a minute | Burst |
|---|---|---|
| Personal | 30 | 10 |
| Team | 120 | 40 |

```rust
let left = limits.take(&key, now)?;
```

**Next step**

Say the word and I will raise the team limit. See [the plan](https://example.com/plan).
