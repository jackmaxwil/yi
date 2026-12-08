import yi_sdk as yi
from yi_sdk.testing import faux

# A stand-in model that runs `git status`. approve="ask" with no function refuses every ask, so
# only what a rule names runs.
with faux([{"tool": "bash", "args": {"command": "git status --short"}}, "The tree is clean."]) as model:
    a = yi.ask("Is the tree clean?", model=model, approve="ask", allow=["bash git status*"])
    b = yi.ask("Is the tree clean?", model=model, approve="ask")
print(a.final, b.final)
