---
version: 0.1427.0
ledger+: day-one safety: kill switch, spend and cache alerts | a route whose reply reports cache writes is billed as write-billed even where its catalog entry says the provider caches its own prefix, so an upstream that ignores the marks raises the zero-read notice and names the host that billed it (`cache_miss::an_implicit_route_that_bills_writes_raises_the_notice`, T0)
raise: crate runtime +4, tests +16
---

A session's cache tripwire asked the catalog whether a route is write-billed, and the catalog answers by model name: `Engine::of_route` gives `Breakpoint` to ids starting `anthropic/`, `claude-`, `openai/` or containing `gemini`, and `Prefix` to everything else. A `Prefix` route was then treated as never billing a write. On 2026-12-04 one route, `amazon/ergo-1.0` served by Amazon Bedrock through OpenRouter, wrote 116,893,566 cache tokens over 300 requests and read back none of them. Folding that session gives misses [gap exceeded TTL 5, previous write not read 243, unexplained 54, upstream switch 1] and, before this change, no notice at all: the tripwire, its notice and the reuse alarm all gate on that one flag, and `MissCause::WriteNotRead` on 243 comparisons had no path to one.

Billing is now read from the reply as well as the catalog: a request that reports cache writes is write-billed whatever its engine. The notice also names the host that billed, which is the fact an owner needs to route the model elsewhere.

The ceiling is deliberate. `billed` reads the current request, so a route that writes on one request and not the next keeps the quiet path on the write-free one, which needs per-route state this change does not add. No cause is claimed for the upstream's blindness: the fold files 5 of that session's misses under an expired TTL, 1 under an upstream switch, 243 under a previous write not read, and 54 under nothing it can name, so what the endpoint did with the cache points is still open.
