---
version: 0.1384.0
issue: #1908
ledger~: skills: catalog ladder, `$name`, Yi's triggered skills | a child's catalog one pointer to it | discovery reads skills from the project Ruler source
ledger~: skills: catalog ladder, `$name`, Yi's triggered skills | a skill saying `within: <path>` is listed, triggered, classified and read only in a repository holding that path | applicability filtering happens before project shadowing
ledger~: skills: catalog ladder, `$name`, Yi's triggered skills | the whole skill at `yi://skills/<name>` | the skill index honors `skills.global`
---

Discover skills from the repository's Ruler source as well as the existing roots, apply project shadowing only after applicability checks, and give the skill index the same configured global names as the catalog. An inapplicable project override no longer hides a usable home skill, and `yi-ideate` resolves from `.ruler/skills/yi-ideate/SKILL.md`.

