---
version: 0.1603.0
issue: Closes #3225
ledger+: skills: catalog ladder, `$name`, Yi's triggered skills | ; nine bundled skills teach work rather than a Yi tool, on any project, language or git host: `ideate`, `prototype`, `architecture`, `tickets`, `code-review`, `ship`, `frontend`, `configure`, `write-skill` (`skills_e2e::the_index_serves_every_bundled_skill_whole_and_only_where_it_applies`, T0)
---
Yi now ships nine skills for the work around the code, written for any project and any git host.

- `ideate` turns a rough idea into a design: read first, all the ideas before any criticism, a
  verdict on each, rounds of real questions, then a write-up. `prototype` settles one question with
  throwaway code, `architecture` finds where the structure costs the most, and `tickets` turns a
  settled design into issues.
- `code-review` asks seven questions of a change and tries to disprove each finding before it
  reports it. `ship` commits, pushes, opens the pull request, reads failing checks and answers the
  review on GitHub, GitLab and Forgejo, and stops at the step the user named. In Yi's own
  repository `land` still says how a branch lands.
- `frontend` builds an interface and judges it from its pictures.
- `configure` says where each wish belongs (a setting, a rule, project instructions, a skill, a
  memory) and never loosens Yi's own permissions. `write-skill` writes, tests and vets a skill.

What running them found: a `mode: gate` rule refuses once and then lets a second try through unless
`gap: 1` is set; `match_phrases` count only under `skills.routing` `preview` or `auto`; a kernel
value given to a reader is cut at 4,096 characters, so `code-review` hands readers the change as a
file. The skills say so.
