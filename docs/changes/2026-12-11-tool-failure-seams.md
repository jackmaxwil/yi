---
version: 0.1429.0
issue: Refs #2889
shares: #2866 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2865 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2861 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2823 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2822 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2817 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only, not the sections that pull request touches
shares: #2869 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only
shares: #2868 this branch edits YI_DESIGN §2's web-search bullet and §7.9 only
shares: #2885 this branch rewrites the web_search description's first sentence for four providers and pages a text address in fetch; that pull request edits the same description block for deferred guides and the Resolver's fields
growth: +531 src, five seams and four provider dialects; the 20 KB argument cap was written and deleted, since it refused a 34,500-byte and a 120,031-byte argument that tools bound themselves
raise: crate ai +326, crate cli +13, crate kernel +34, crate loop +52, crate runtime +12, crate tools +91, tests +515, comments +7
ledger~: web_search (OpenRouter server search) | gated OpenRouter credential | the search model's provider's own server search (OpenRouter + Exa, Anthropic `web_search_20250305`, OpenAI Responses `web_search`, Google grounding), with citations also read from the answer's links; `models.webSearch` else the primary, one warning naming the setting when that provider has no search, and exit 2 only for an explicitly named one that has none
cut: crates/cli/src/roles.rs | "openrouter/deepseek/deepseek-v4-flash" | a hardcoded search model is a default a user on another provider cannot use
cut: crates/runtime/src/ride.rs | say which todo this call works on | the guard charged two calls for one mistake; a call now adopts the running or next item
cut: crates/ai/tests/web_search.rs | assert!(matches!(*error, SearchError::Protocol(_))); | that assertion pinned the defect: a missing annotation set was called malformed
cut: crates/ai/src/search.rs | .ok_or_else(|| SearchError::Protocol("message.annotations is missing".to_owned())) | the strict annotation requirement is what lost six searches
cut: none docs/YI_DESIGN.md
---

A session of nine days, 939 tool calls and 140 failures, split into the five seams that cost
most of them.

The todo guard refused every work call that named no todo while an item was open, 49 times, and
the 30 calls batched behind each refusal died with it. `Ride` now adopts the running item for a
call that names none, and refuses only when nothing is running, so the item still closes on the
proof of the call that did the work.

A message is admitted whole. Every call is validated before any of them runs; one call that
cannot run answers with its own reason and its siblings say the message was refused, so one
validation error costs one round trip instead of one per call. A 20,000-byte ceiling on one
call's arguments was written and removed: it refused a 34,500-byte held answer and a
120,031-byte reader argument, both of which their tools bound themselves, and the write that
started the idea never reached the loop at all because the model's output limit fired first.

A read that finds no such path now lists the nearest existing directory and its entries, cut and
named, instead of answering only `No such file or directory`; thirteen invented paths in that
session each cost an extra `ls`.

`web_search` was OpenRouter-only in three places: the credential it resolved, the server tool it
sent, and the citation shape it required. It now picks its dialect from the search model's
provider, reads citations from whichever shape arrives or from the answer's own links, and uses
`models.webSearch` else the primary model, with no hardcoded default and a named refusal for a
provider that cannot search.

A link planted at a kernel's own connection directory used to fail that kernel's next boot, and a
dead kernel's link stayed in `kernel-connections` forever, refusing every later session there: the
boot now unlinks the link (never its target) and rebuilds the directory, and the sweep removes a
dead pid's entry whether it is a directory or a link.

An instruction file's `yi://skills/<name>` addresses are now resolved by a test, so an address
that nothing serves fails the build rather than the first reader.
