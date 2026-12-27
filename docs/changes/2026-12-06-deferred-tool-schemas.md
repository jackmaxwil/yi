---
version: 0.1447.0
decisions: D872
issue: Refs #2682
shares: #2705 deferred tool schemas build on the session-tools branch; this PR does not rework its lines
shares: #2726 deferred tool schemas share the runtime tool table with the rewind changes
shares: #2728 deferred tool schemas share the runtime tool table with the task-board changes
shares: #2729 deferred tool schemas share the runtime tool table with the compaction changes
shares: #2724 deferred tool schemas share the runtime and wire surfaces with this PR
shares: #2690 the deferred schemas share the show guide fixtures with this PR's changes
cut: none crates/runtime/src/fetch/docs.rs
cut: none crates/runtime/src/plan/tool.rs
cut: none crates/tools/src/orient.rs
cut: none scripts/guardrails/baselines/tool_surface.json
shares: #2656 deferred tool schemas share the request-budget baseline with this PR's settings changes
growth: +347 the `shape_only` reducer, the `table_schema` seam and its ten tool overrides, the `yi://tools` index with its `/schema` arm and `ToolIndex` seam, six new tool guides and the refusal address; weighed for deletion: deriving each guide body from the served schema instead of new prose constants (rejected: the prose is the teaching the schema cannot carry), a second table of schemas beside the guides (rejected: one `ToolDoc` table serves both), and the plan tool's private `table_schema`, deleted for `yi_tools::shape_only`
raise: crate runtime +309, crate tools +38, tests +181, comments +11
decision: the tool table defers every deferred tool's parameter prose to `yi://tools/<name>`, not four of them: plan, get_context, wait, web_search, show, offer, annotate, ask_user, session_search and session_new keep their shape in the table and their prose in the guide, `yi://tools` indexes every tool with its state and its first line, `yi://tools/<name>/schema` serves the whole schema, and a refusal names that address | D382 stopped at four tools and the table grew again with the session and show tools; the guide-read rate is flat below root, and an index the model can open is what makes the address findable | drop the ten `table_schema` overrides and `shape_only`, restore D382's four-tool set
---

The tool table defers parameter prose for ten tools instead of four. `plan`, `get_context`, `wait`, `web_search`, `show`, `offer`, `annotate`, `ask_user`, `session_search` and `session_new` keep their type, enum, bound, default and required keys in the table and move every `description` below the schema root to their guide. A new `shape_only` reducer in yi-tools does the stripping, `Tool::table_schema` is the seam every tool inherits and the ten override, and the adapter sends the table entry from it, so the provider validates and decodes exactly what it did before.

Each of the ten gets a guide at `yi://tools/<name>` carrying its prose and its whole schema, and `yi://tools/<name>/schema` serves the schema alone, so a call that fails validation can be answered by reading one address. The refusal now names it: a deferred tool's failed `validate` appends `read("yi://tools/<name>/schema")` to the reason, while a core tool's refusal stays as it was.

`yi://tools` is new: the session's own tool table read through a `ToolIndex` seam, one line per tool with its first description line, split into whole tools and shape-only ones. The tool surface lock and the guide-body fixture move with the table.

The `tool-schemas` skill teaches the mechanism: what the table shows, the three addresses, and the refusal that names one.

Still to land: the `defer_tool_schemas` lever and the tier-2 journey.
