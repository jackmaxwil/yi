"""yi.place: one address for where work runs, ``run://<host>/<runtime>/<image>``.

``<host>`` is ``local`` or a name in the ``hosts`` config; ``<runtime>`` is ``boxlite`` (a cell can
start a microVM) or ``docker`` (only a child session or a root can be placed in one, with
``isolation="container:<image>"``, so ``open`` refuses it and says so). The image is the rest of the
path and may hold ``/``, ``:`` and ``@``.

    box = await yi.place.open("run://local/boxlite/alpine", name="lab", network=False)
    print(yi.place.parse("run://build1/boxlite/kalilinux/kali-rolling"))
"""
from __future__ import annotations

import re
from typing import Any, NamedTuple

from . import boxlite

__all__ = ["Address", "open", "parse"]

_HOST = re.compile(r"^[A-Za-z0-9._-]+$")
FORM = "run://<host>/<docker|boxlite>/<image>"


class Address(NamedTuple):
    host: str
    runtime: str
    image: str


def parse(address: str) -> Address:
    """Splits an address into ``host``, ``runtime`` and ``image``; raises ``ValueError`` naming the form."""
    if not address.startswith("run://"):
        raise ValueError(f"{address!r} is not {FORM}")
    parts = address[len("run://"):].split("/", 2)
    if len(parts) != 3 or not all(parts):
        raise ValueError(f"{address!r} is not {FORM}")
    host, runtime, image = parts
    if not _HOST.match(host):
        raise ValueError(f"{address!r}: the host takes letters, digits and . _ -")
    if runtime not in ("docker", "boxlite"):
        raise ValueError(f"{address!r}: the runtime is docker or boxlite, not {runtime!r}")
    if image.startswith("-"):
        raise ValueError(f"{address!r}: {image!r} is not an image")
    return Address(host, runtime, image)


async def open(address: str, **kwargs: Any) -> "boxlite.Box":
    """Starts a box at ``address`` and returns it; ``kwargs`` are those of ``yi.boxlite.run``."""
    found = parse(address)
    if found.runtime == "docker":
        raise ValueError(
            f"{address}: a cell starts boxlite boxes only; place a child with rlm.run(isolation='container:{found.image}')")
    on = None if found.host == "local" else found.host
    return await boxlite.run(found.image, on=on, **kwargs)
