---
version: 0.1581.0
decisions: D921
issue: Refs #1719
raise: crate acp +20, crate console +106, crate runtime +51, comments +10, tests +104
growth: +177 the cache-only read, the slow-provider names in the reply and pane, and their in-file tests; weighed for deletion: a second copy of the discovery cache read, now one helper the picker and settings share
decision: A `_yi/settings` read answers from the bundled catalog and the discovery cache, never from provider discovery | opening Settings on a fresh daemon drew `request timed out: Settings(PaneId(2), Read)` after the settings handler called `usable_routes()`, which probed every custom provider serially and exceeded the console's 10 s deadline; the same reply answered in about a second warm, carrying 440 routes and 47 KB | send settings back through `available_models()`
---

The settings pane has a 10 s request deadline. `usable_routes()` was calling `available_models()`, which discovers every custom provider with no declared models, serially, before the settings reply could be built. On a cold daemon with a slow provider, that is a timeout; the pane then reports `request timed out: Settings(PaneId(2), Read)`.

The read now uses the bundled catalog plus whatever discovery already cached. The picker's cached path and the settings read share one helper, so neither sends HTTP from a path that has a deadline. The reply keeps the current model route, and a background pass warms discovery for the next open. The reply names the providers whose list is not in yet; the model search says so, and a full `provider/id` typed for one of them saves as typed rather than the fuzzy match below it. Every model setting's current value is added back to the list.
