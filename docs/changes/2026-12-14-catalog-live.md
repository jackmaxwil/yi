---
version: 0.1538.0
decisions: D900
issue: Refs #3066
growth: +135 the live catalog costs a stamp check per lookup window and a second resolution on a miss; nothing replaces a deleted line, so the bytes buy the one thing the old shape could not do, and the picker keeps a no-read accessor rather than a second copy of anything
decision: a model lookup re-reads the catalog cache when its files move, and a miss on a fetchable provider may spend one fetch | a daemon worker outlives every refresh, so "the next session reads the file" is never a next process, and a model published since the last refresh stayed unknown | revert by dropping the stamp recheck in Live and the learn branch in select_model: both are local to catalog.rs and discover.rs, and no schema, file format or wire shape moves
ledger~: model catalog refresh | for the next process to read | within a recheck window in any process already running, and a miss on a fetchable provider spends one bounded fetch before the refusal stands
raise: comments +6
raise: crate ai +132
raise: crate runtime +0
raise: tests +445
cut: crates/ai/src/catalog.rs | static SHARED: OnceLock<Catalog> = OnceLock::new(); | the once-only snapshot is what refused a refreshed model, so the process-long initialiser went with it
---
A model the catalog refresh had written was refused as `unknown model openrouter/deepseek/deepseek-v4.1-flash-1214 (use provider/id)` by a session that had been open before the refresh. Resolution read one snapshot of the cache files and kept it for the process's life, and the daemon reuses one worker per repository, so "the next process reads it" never came: the worker outlived the refresh and the installed binary kept its bundled floor, which no fetched entry reaches.

`Catalog::shared` now serves a catalog that is rebuilt only when a cache file's length or mtime moved, checked at most once every `RECHECK` (two seconds), so a refresh another process wrote reaches a running session without a restart, and a lookup with nothing new on disk parses nothing. The process that lands a file rechecks on its next lookup: `write_atomic`'s catalog callers touch it, and the on-demand path touches it after its attempt. The model picker keeps reading without a disk check, because it runs on the input thread, so it serves the last build.

A miss on a provider whose catalog `yi_ai::refresh` can fetch (a list adapter, or an account-only provider with a credential) now attempts one refresh and looks again, which is the shape `local::on_demand` already gives a dynamic provider. One attempt per provider per five-minute cooldown, so a typo cannot pull the catalog per keystroke, and the cooldown's claim is also what keeps two callers from fetching at once. The attempt applies the wall and the session's proxy, honours `catalog.enabled`, and a failed attempt leaves the refusal standing, so what a typo reads does not change.

The proof is `catalog_live::a_model_refreshed_while_the_session_ran_resolves`: one `yi acp` process opens a session, its first `session/set_config_option` for the model is refused with that exact line, the cache file gains the entry, and 2.09 s later the same request on the same process settles with the route as the session's model, twice. `catalog_refresh::a_miss_on_a_catalog_provider_learns_the_model_once` drives the miss without a network: one fetch, the model learned, a second miss inside the cooldown refused, a provider with no list adapter never fetched, and the picker's cached accessor never fetching at all.
