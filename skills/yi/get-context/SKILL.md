---
name: get-context
description: >
  How to use the orientation packet: when one call replaces a round of
  exploring, what each layer is for, which arguments sharpen it, and what to do
  when a layer is absent or cut. Use at the start of a task in a repository you
  have not read this session, and before touching unfamiliar code. Do NOT use
  to find a known symbol (grep), to read a file (read), or a second time in the
  same repository: a second packet rarely adds what grep or read cannot.
covers: tool:get_context
match_phrases: |
  ask: get context | use get_context | context packet | orientation packet
  ask: orient yourself | orient in repo | get oriented | learn the codebase
  ask: explore the codebase | explore the repo | understand this repo
  ask: familiarize with codebase | unfamiliar code | where do i start in repo
  ask: overview of the code | build context first | never seen this repo
near_miss: |
  How large is this model's context window?
  In the context of sales, what does churn mean?
  Get me the file you mentioned.
  Explore other name ideas.
  Create a new repo for the demo.
---

# get_context

`get_context(task=..., paths=..., symbols=..., include=..., budget=...)` -> read the header -> follow the ranked slices, symbols, or tests -> `read`, `grep`, `edit`, or build a child `partition`

## When

Call it at the start of a task, when entering an unfamiliar crate or folder (`paths=["src/foo"]`), or when building a tight `partition=[...]` for a child.
Skip it when you already know the exact file (`read`) or exact literal (`grep`).

- `task`: plain words for ripwire's task map, doc mentions, and task-ranked file skeletons.
- `paths`: directories or files to scope ripwire and skeletons to (a single directory narrows ripwire's index to that subtree).
- `symbol` / `symbols`: one or up to three function or type names for callers, callees, and `--uses` (type/const/trait uses).
- `include`: opt-in layers: `"bodies"` (inline top bodies), `"tests"` (reaching test files via `--affected`), `"docs"` (design docs via `--recall`), `"heat"` (repo-wide git churn), `"issues"` (`.yi/mining/issues.jsonl`).
- `budget`: total packet byte budget (default 12,000, range 2,000..64,000).

## Parent-to-child briefing

Focused calls emit `## partition slices` with `local://path#Lstart-end` URLs. From `ipython`, call `ctx = (await yi.tools.get_context(task=..., paths=[...], include=["tests"])).value` and pass `[s["url"] for s in ctx["slices"]]` directly as a child's `partition`.

## Read the header first

The packet opens `COMPLETE` or `PARTIAL - k of n layers`. A missing asked layer prints `absent: <reason>` under its heading. Global `git change heat` is omitted on focused calls unless `include=["heat"]` is passed.

| Layer | Needs | Use it to |
|---|---|---|
| task map | `task`, ripwire | pick the first files, signatures, and doc mentions |
| symbol neighborhood | `symbol` / `symbols`, ripwire | see callers, callees, and `--uses` |
| file skeletons | source files | see declaration heads ranked by task hits, then symbols, then heat |
| affected tests | `include=["tests"]`, ripwire | find test files reaching the target files |
| relevant docs | `task` doc mentions or `include=["docs"]` | surface design docs naming the matched symbols |
| symbol bodies | `include=["bodies"]`, ripwire | inline top symbol bodies within `budget` |
| partition slices | `task` / `symbols` / `paths` | hand `local://path#Lstart-end` URLs to children |
| gate commands | manifest (`justfile`, `Cargo.toml`, ...) | learn the check command |

## Capped and walled layers

Every cut names what it kept over what existed, the cap, and the follow-up call. Paths denied by `deny_read` are stripped from ripwire output and slices and reported as `[... N walled path(s) hidden]`. Run the follow-up call a notice names instead of repeating the same `get_context` call.
