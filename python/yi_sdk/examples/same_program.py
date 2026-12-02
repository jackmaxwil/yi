import asyncio, json

import yi_sdk.aio as yi

NOTE = "---\nname: greeting\ndescription: what the greeter said\ntype: project\n---\n{}\n"


async def main():
    async with yi.session() as s:                 # outside: a private yi acp; in a cell: the cell's session
        await s.run("Say hello.", name="greeter")
        said = (await s.result("greeter", timeout=60)).text
        fork = await s.tree().fork("probe")
        diff = await fork.diff()
        await fork.discard()
        await s.memory.save(NOTE.format(said))
        note = await s.memory.read("greeting")
    print(json.dumps({"child": said, "diff": diff.files, "note": note.text}))


asyncio.run(main())
