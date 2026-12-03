import yi_sdk as yi
from yi_sdk.testing import faux

# Each step reports 600 fresh tokens: the limit lets the first run and stops the run at the second.
step = {"tool": "bash", "args": {"command": "ls"}, "tokens": 600}
with faux([step, {**step, "id": "again"}, "Surveyed."]) as model:
    a = yi.ask("Survey the tree.", model=model, approve="yolo", tokens=1000)
print(a.final)
print(a.error)
