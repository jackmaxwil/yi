---
version: 0.1669.0
decisions: D992, D993
issue: Refs #1573
decision: a chapter of `.ruler` that serves one job keeps its always-true rules in `AGENTS.md` and holds the rest, word for word, in that job's skill under `.ruler/skills`; `check_agents_md.py` fails when `AGENTS.md` is larger than the instruction budget in `budget.rs` (amends D289) | `AGENTS.md` reached 50,839 bytes of a 49,152-byte budget, so since 2026-12-29 no Yi session in this repository was sent the `# Never` chapter, and only a cut row at the end said so | move the chapters back from the five skills, run `ruler apply`, raise the budget and delete the size check
decision: `bash` and `ipython` keep their contract in the tool description and name `yi://skills/bash` and `yi://skills/ipython` for approvals and recovery; `spec` names its skill for the worked check (amends D382) | each fact was paid for on every request while the covering skill taught it or now does | restore the three descriptions from this change's parent
shares: #3284 both edit crates/runtime/src/prompts/doctrine.md: this branch rewrites the todo section, #3284 the last paragraph of "Never simplify away"
shares: #3344 both edit crates/tools/src/builtins.rs and ipython.rs: this branch rewrites the two tool descriptions, #3344 the refusal and limit code below them
shares: #3348 both edit crates/tools/src/builtins.rs, skills/yi/bash/SKILL.md and skills/yi/subagents/SKILL.md: this branch rewrites the bash description, its approval text and adds "Running several", #3348 the timeout note, what ends a job and the remote link
cut: crates/runtime/src/prompts/doctrine.md | Every multi-step request becomes a todo list before work starts, and each | the todo section right below it says the same
cut: crates/runtime/src/prompts/identity.md | - get_context: one orientation packet. Call it first in a repository you have not read this | the method's first step says it, and the tool describes itself
cut: crates/runtime/src/prompts/delegation.md | Two kinds of child, named apart because their rules differ. A reader | the rules below name each kind; the roles are a table in the subagents skill
cut: none crates/runtime/src/prompts/memory.md
cut: none crates/tools/src/prompts/agent_browser.md
cut: none crates/tools/src/prompts/fast_decomp.md
cut: crates/tools/src/prompts/ripwire.md | and a zero means none found, never none exists. Uses of a type are invisible | one shorter line says the same
cut: none .ruler/080-testing.md
cut: none .ruler/082-skills.md
cut: none .ruler/085-tui.md
cut: none .ruler/095-tracking.md
cut: none .ruler/097-landing.md
cut: none AGENTS.md
cut: none scripts/guardrails/baselines/tool_surface.json
cut: skills/yi/bash/SKILL.md | destructive command and git fetch/pull/push ask. A command needing the | since D902 no call asks in auto mode, so the line sent the model to wait for a question that never comes
raise: tests +5
---

Yi reads its whole rule file again in this repository, and its first request is smaller everywhere.

`AGENTS.md` had outgrown the 49,152 bytes Yi keeps of it, so the `# Never` chapter reached no session.
The testing, skill, terminal UI, tracking and landing chapters now keep the rules that always hold and
name a skill (`yi-refute`, `yi-dogfood`, `yi-tui-verify`, `yi-track`, `yi-forge`) that carries the full
text word for word. The file is 34,881 bytes, and a check fails when it passes the budget again.

Yi's own prompt says each fact once. The todo, delegation and memory sections are rewritten shorter, the
tool list no longer repeats the tool table, the `bash`, `ipython`, `read`, `todo` and `spec` descriptions
keep their contract, `bash`, `ipython` and `spec` naming a skill for the rest, and the plugin cards are a few lines each. What left
the prompt and was not already taught moved into the `subagents`, `bash`, `spec`, `ripwire` and
`fast-decomp` skills. The `bash` skill also stops saying a refused command asks in auto mode: since D902
no call asks there.

Measured on the captured first request: 125,822 to 104,165 bytes in this repository, and 72,062 to 64,950
in an empty one.
