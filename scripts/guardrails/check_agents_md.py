#!/usr/bin/env python3
"""AGENTS.md is ruler output that is tracked so a lane carries the rules: it must hold every .ruler
rule verbatim and no rule whose file is gone, or `ruler apply` was not run after an edit. It must also
fit the bytes Yi keeps of it, read from budget.rs: past them Yi drops the tail.
Incident: on 2026-12-29 the file passed the cap by 1,687 bytes and no session was told the `# Never` chapter."""
import re, sys, pathlib
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from _common import ROOT, fail

agents = (ROOT / "AGENTS.md").read_text() if (ROOT / "AGENTS.md").is_file() else ""
rules = sorted((ROOT / ".ruler").glob("*.md"))
stale = [f".ruler/{rule.name} is not in AGENTS.md; run: ruler apply"
         for rule in rules if rule.read_text().strip() not in agents]
stale += [f"AGENTS.md carries {source}, which no longer exists; run: ruler apply"
          for source in re.findall(r"<!-- Source: (\.ruler/[^ ]+) -->", agents) if not (ROOT / source).is_file()]
cap = re.search(r"project_instructions: Bytes\(([\d_]+)\)", (ROOT / "crates/context/src/budget.rs").read_text())
size = len(agents.encode())
if not cap:
    stale.append("no `project_instructions: Bytes(N)` in crates/context/src/budget.rs; point this check at the new home of the cap")
elif size > int(cap[1]):
    stale.append(f"AGENTS.md is {size:,} bytes and Yi keeps {int(cap[1]):,}, so its last rules reach no session; "
                 f"move a job's rules into its skill under .ruler/skills and leave a pointer")
fail(stale, "agents_md")
