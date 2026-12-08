import pathlib

import yi_sdk as yi

draft = {"tool": "write", "args": {"path": "notes.md", "content": "draft\n"}}
with yi.testing.faux(replies=[draft, "Wrote it."]) as model:
    a = yi.ask("Draft the notes.", model=model, isolation="worktree", approve="yolo")
print(a, pathlib.Path("notes.md").exists())    # the draft is in a lane of its own, not this checkout
try:
    yi.ask("Draft the notes.", here=True, isolation="worktree")
except yi.Failed as refused:                    # this directory and a worktree: refused at launch, by name
    print("refused:", "--here works in this directory" in str(refused))
