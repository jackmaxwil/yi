import asyncio

import yi_sdk.aio as yi


async def main():
    print(await yi.ask("What does this repository do?"))
    async with yi.session() as s:
        turn = await s.start("Refactor the parser")
        async for delta in turn.text:
            print(delta, end="")
        print("\n" + (await turn.result()).final)


asyncio.run(main())
