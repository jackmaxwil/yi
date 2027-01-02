---
name: yi-dogfood
description: Dogfood a change to what the model reads about a Yi tool — the claims ledger, probes on real inputs, and the sections the tool-surface lock makes a PR owe
match_phrases: |
  ask: dogfood | dogfood the change | dogfood the tool | dogfood new tool
  ask: dogfood and review | dogfood then ship | dogfood fix bugs
  ask: dogfood skill | test the tool | try the new tool
  ask: try out all your tools | probe the tool | claims ledger
  ask: tool description change | tool surface lock | does yi use tool
near_miss: |
  What does this description mean?
  Which tools do you have available?
  Run the test suite.
  Is there a tool for renaming files?
---

# Dogfooding a tool

The request-budget gate locks what the model reads: every registered tool's description and
schema, each kernel extra and the identity fragment (`scripts/guardrails/baselines/tool_surface.json`).
When it fails with `tool surface changed`, run
`python3 scripts/guardrails/check_request_budget.py --update`, commit the two baselines alone as
a `Ratchet:` commit, and `just pr-body` prints the sections the PR now owes. A green suite is
where this starts: every D171 defect sat beside passing tests.

1. **Claims.** List every sentence the model will read about the change — description,
   schema docs, errors, hints that name a remedy — as `claim · check · result`. Derive the
   claim from the thing where you can (the format list from the wheel), test it where you
   cannot, and run every remedy a hint names in the real venv or shell. This table is the
   PR's `## Claims ledger`, owed for any changed or added key.
2. **Probe.** Every suspicion becomes a minimal probe before it is a finding: N threads on
   one new input, the limit and the limit plus one, one bad part, a content change that keeps
   the timestamp, a cancel, a non-UTF-8 name. Walk the ten classes in
   docs/plans/2026-09-10-dogfood-method-and-mandates.md §3; give each finding its evidence
   and P1 (wrong or unsafe), P2 (costly) or P3 (polish).
3. **Close.** Each finding: a real-producer fixture (never Yi's output, a user's file or a
   benchmark's answer key), a test seen red under a mutation, the fix. An added key also owes
   `## Neighbour matrix` (the tool against read, grep, edit, write, bash and the kernel) and
   `## Dogfood` (the inputs run and what came back).

The corpus sampler, census, scripted player and replay in the plan's §4 are its phase 2, and
the tier-2 journey in §7 is phase 3; neither is built, and there is no `dogfood` recipe yet.
Until they land, `## Dogfood` records the calls you ran by hand. Report only counts, kinds,
timings and the one line that shows each defect.

# A skill for every tool: the rules

The owner, 2026-10-10: "every major agent tool/feature needs a corresponding skill". Again
2026-10-30, reviewing #1891: "every new feature, tool, pattern, etc available to Yi, MUST BE TAUGHT
TO YI with a visible schema and skill. Skills are lazy loaded with a pointer but always a
representative description and compact info."

- **Major** is every tool a root session's model can call and every row of the plugin table
  (`yi_tools::plugin::PLUGINS`). Beyond those, a `yi` subcommand or flag the model may run, a config
  key, or a marker or file format it reads or writes is taught the same way, in a skill; no gate
  reads those kinds yet, so the reviewer enforces them. A feature nobody taught is half-shipped, and
  a pull request that adds one without its skill is not done.
- **Covered** means a shipped `SKILL.md` (under `skills/` or `python/skills/`) whose frontmatter
  says `covers: tool:<name>` or `covers: plugin:<name>` (a comma list), or an on-demand tool guide
  served at `yi://tools/<name>`.
- `request_budget::every_model_tool_and_plugin_is_covered_by_a_skill_or_pending` enforces it. Its
  `PENDING` list holds the gaps that predate the rule and may only shrink: a covered entry fails
  until it is removed, and a `covers:` naming a tool or plugin that no longer exists fails too.
- A feature lands with its skill, and deleting one deletes its skill. `yi update` replaces
  the bundled skill directory whole, so a deletion reaches every install.
- The content bar: a skill teaches what the tool description cannot — when to reach for this tool
  over another, how its calls combine, and how to recover from its failures. It never restates
  the schema or the description; the duplication gate refuses that.
- A person's words reach a skill only through its phrases: `match_phrases:` holds 12 to 24, three at most of one
  word, and `near_miss:` four sentences that must not fire them. `request_budget::every_skill_here_carries_phrases_that_fire_only_when_they_should`
  holds both; the `har*` copies are exempt, their source being elsewhere.
- A feature with no tool schema carries its shape in the skill's opening lines: a subcommand's usage
  line and output shape, a config key's type and default, a marker's grammar. A tool's own schema is
  already visible to the model, so its skill points at it.
- The catalog line is the first 60 characters of `description` (`DESCRIPTION_CLIP`), so lead with
  what the feature is and when to reach for it. Under budget pressure the trailing skills fall to a
  bare-name list; a skill that falls there, or a description that needs the body to make sense, is a
  defect.
- The pull request body says where Yi is taught: the skill path and the catalog line as rendered.
- Skills load lazily: one catalog line each, the body on `read("yi://skills/<name>")`. A plugin's
  own skills sit behind one pointer skill and are never listed.
