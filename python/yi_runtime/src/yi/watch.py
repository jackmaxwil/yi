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

import rlm

__all__ = ["create", "list", "show", "check", "cancel"]

create = rlm.watch
list = rlm.watchers
show = rlm.watcher
check = rlm.check_watcher
cancel = rlm.cancel_watcher
