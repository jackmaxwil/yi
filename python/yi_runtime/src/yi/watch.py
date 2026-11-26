"""yi.watch: durable multi-hour watchers over ``rlm``.

    create    arm a durable watcher with success, failure, stall and progress probes
    list      list this session's watchers and their live probe state
    show      inspect one watcher by id (conditions, last probe, last output)
    check     run an immediate probe and return ``{watcher, summary}``
    cancel    stop a watcher by id

Watchers poll on the host with zero LLM tokens across disconnects, sleep and
transient SSH/network errors, waking the session with evidence on whichever
trigger fires first.

    from yi import watch
    job = await watch.create("test -f /work/done", every="2m", stall="30m")
    rows = await watch.list()
    await watch.cancel(job["id"])
"""
from __future__ import annotations

from typing import Any

import rlm

__all__ = ["create", "list", "show", "check", "cancel"]


async def create(
    probe: str,
    *,
    every: float | str | None = None,
    success: str | None = None,
    fail: str | None = None,
    fail_probe: str | None = None,
    progress: str | None = None,
    stall: float | str | None = None,
    timeout: float | str | None = None,
    todo: str | None = None,
    label: str | None = None,
    delivery_mode: str | None = None,
) -> dict[str, Any]:
    """Arm a durable multi-hour watcher; returns the created watcher job dict.

        job = await yi.watch.create("test -f /work/done", every="2m", stall="30m")
    """
    return await rlm.watch(
        probe,
        every=every,
        success=success,
        fail=fail,
        fail_probe=fail_probe,
        progress=progress,
        stall=stall,
        timeout=timeout,
        todo=todo,
        label=label,
        delivery_mode=delivery_mode,
    )


async def list() -> list[dict[str, Any]]:
    """List this session's durable watchers as stored by the host.

        rows = await yi.watch.list()
    """
    return await rlm.watchers()


async def show(job: str) -> dict[str, Any]:
    """Return one durable watcher by ``id``, including its latest probe state and output.

        detail = await yi.watch.show("watch-1234")
    """
    return await rlm.watcher(job)


async def check(job: str) -> dict[str, Any]:
    """Run one immediate probe on watcher ``job`` and return ``{watcher, summary}``.

        result = await yi.watch.check("watch-1234")
    """
    return await rlm.check_watcher(job)


async def cancel(job: str) -> dict[str, Any]:
    """Cancel durable watcher ``job`` by ``id``; it stops polling.

        await yi.watch.cancel("watch-1234")
    """
    return await rlm.cancel_watcher(job)
