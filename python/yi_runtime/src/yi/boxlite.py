"""yi.boxlite: hardware-isolated microVMs from a cell, started and owned by the Yi host.

A cell sends typed requests (``place.*``); the host runs the ``boxlite`` program outside the cell's
sandbox, asks the person before a box gets more than the default (open internet, a published port,
big memory), and removes every box when the session ends. A cell never names a program, a host
path or a flag. ``boxlite`` must be on the host's PATH (``curl -fsSL https://sh.boxlite.ai | sh``;
the error says so when it is not) and needs Apple silicon on macOS or KVM on Linux.

    box = await yi.boxlite.run("kalilinux/kali-rolling", name="lab", allow_net=["deb.debian.org"])
    out = await box.exec("uname", "-a")          # Result: .ok, .output, .exit_code
    await box.write("/tmp/x.txt", "hi"); print(await box.read("/tmp/x.txt"))
    await box.down()
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import Any

import rlm

__all__ = ["Box", "BoxliteError", "Result", "run", "ls", "get", "COVERED", "EXCLUDED"]

COVERED = {
    "run": "yi.boxlite.run",
    "exec": "Box.exec, Box.sh",
    "cp": "Box.write, Box.read",
    "list": "yi.boxlite.ls",
    "rm": "Box.down",
    "start": "Box.start",
    "stop": "Box.stop",
    "restart": "Box.restart",
    "inspect": "Box.inspect",
    "logs": "Box.logs",
    "stats": "Box.stats",
    "top": "Box.top",
    "kill": "Box.kill",
    "signal": "Box.signal",
    "network": "Box.network",
    "create": "yi.boxlite.run (a box is created and started in one request)",
}

EXCLUDED = {
    "api": "talks to a hosted organization, not a local box",
    "app": "hosted Apps",
    "ci": "GitHub Actions wiring",
    "context": "selects a remote target; the host picks the local runtime",
    "auth": "hosted credentials; a cell never holds one",
    "domain": "hosted domains",
    "agent": "hosted agent instances",
    "serve": "the host starts and owns the one server each box talks to",
    "attach": "needs a terminal a cell does not have",
    "ssh": "needs a terminal a cell does not have",
    "pull": "`run` pulls the image it needs",
    "images": "host image cache, not a box",
    "info": "host runtime facts; `Box.inspect` answers per box",
    "import": "reads a host archive, a path a cell may not name",
    "checkpoint": "needs a remote REST server",
    "volume": "needs a remote REST server",
    "mount": "needs an experimental engine; `lane=True` mounts the checkout",
    "help": "usage text",
}


class BoxliteError(RuntimeError):
    """The host refused or the ``boxlite`` program failed; the message carries its words."""


@dataclass(frozen=True)
class Result:
    """What a command printed (stdout and stderr merged) and how it ended."""

    output: str
    exit_code: int | None
    timed_out: bool = False
    cut: str | None = None

    @property
    def ok(self) -> bool:
        return self.exit_code == 0 and not self.timed_out


async def _ask(kind: str, payload: dict[str, Any]) -> dict[str, Any]:
    try:
        return await rlm.host_request(kind, {k: v for k, v in payload.items() if v is not None})
    except RuntimeError as exc:
        raise BoxliteError(str(exc)) from exc


def _result(reply: dict[str, Any]) -> Result:
    return Result(reply.get("output", ""), reply.get("exit_code"), bool(reply.get("timed_out")), reply.get("cut"))


async def run(image: str, *, name: str | None = None, cpus: int | None = None,
              memory_mib: int | None = None, env: dict[str, str] | None = None,
              ports: dict[int, int] | None = None, network: bool = True,
              allow_net: list[str] | None = None, lane: bool = False, on: str | None = None) -> "Box":
    """Starts a box and returns it once it answers.

    ``ports`` maps a host port (0 picks a free one) to a box port; ``box.address`` is where this
    machine reaches the first. ``allow_net`` limits egress to hosts, ``*.suffix``, IPv4 or CIDR;
    ``network=False`` gives the box no interface. ``lane=True`` mounts this session's checkout at
    its own path, the git files read-only, and runs commands there as its owner.

    ``on="build1"`` puts the box on a machine named in the ``hosts`` config, over ssh; that host
    needs ``boxlite`` on its PATH, and ``lane=True`` is refused there since it cannot see this
    checkout. A box on another host always waits for the person's yes. ``ports`` then publish on
    that machine, not this one.

    A box with the open internet, a published port or more than 4096 MiB or 4 cpus waits for the
    person's yes; with nobody to ask it is refused. The default of ``allow_net=[...]`` or
    ``network=False`` needs no yes.
    """
    reply = await _ask("place.up", {
        "image": image, "name": name, "cpus": cpus, "memory_mib": memory_mib, "env": env,
        "ports": [[host, guest] for host, guest in (ports or {}).items()] or None,
        "network": None if network else False, "allow_net": allow_net, "lane": lane or None, "on": on,
    })
    return Box(reply["name"], image, reply.get("ports", []))


async def ls() -> list[dict[str, Any]]:
    """The boxes this session holds: ``name``, ``image``, ``lane`` and ``ports``."""
    return (await _ask("place.list", {}))["boxes"]


async def get(name: str) -> "Box":
    """A box this session holds, by name."""
    for row in await ls():
        if row["name"] == name:
            return Box(name, row["image"], row.get("ports", []))
    raise BoxliteError(f"no box named {name!r} in this session; yi.boxlite.ls() names them")


class Box:
    """One box of this session. ``ports`` rows are ``{host, guest, address}``."""

    def __init__(self, name: str, image: str, ports: list[dict[str, Any]]) -> None:
        self.name, self.image, self.ports = name, image, ports

    def __repr__(self) -> str:
        return f"Box({self.name}, {self.image}, {self.address or 'no ports'})"

    @property
    def address(self) -> str | None:
        """``127.0.0.1:<host port>`` of the first published port, or None."""
        return self.ports[0]["address"] if self.ports else None

    def address_of(self, box_port: int) -> str | None:
        for row in self.ports:
            if row["guest"] == box_port:
                return row["address"]
        return None

    async def exec(self, *argv: str, env: dict[str, str] | None = None, workdir: str | None = None,
                   user: str | None = None, detach: bool = False, timeout_ms: int | None = None,
                   check: bool = False) -> Result:
        """Runs ``argv`` in the box and waits, 120 s by default, 900 s at most (``timeout_ms``).
        ``detach=True`` starts it and returns. ``check=True`` raises on a non-zero exit."""
        reply = await _ask("place.exec", {
            "box": self.name, "argv": list(argv), "env": env, "workdir": workdir, "user": user,
            "detach": detach or None, "timeout_ms": timeout_ms,
        })
        result = _result(reply)
        if check and not result.ok:
            raise BoxliteError(f"`{' '.join(argv)}` exited {result.exit_code}: {result.output.strip()[-400:]}")
        return result

    async def sh(self, script: str, **kwargs: Any) -> Result:
        """``exec("sh", "-c", script)``."""
        return await self.exec("sh", "-c", script, **kwargs)

    async def write(self, path: str, content: str) -> None:
        """Puts text at the absolute ``path`` in the box. Under the box's /tmp the host stages
        through /var/tmp, since ``boxlite cp`` refuses /tmp."""
        await _ask("place.put", {"box": self.name, "path": path, "content": content})

    async def read(self, path: str) -> str:
        """The text of the file at ``path``; a file over 1 MiB comes back cut, and ``Box.read_cut``
        says so."""
        reply = await _ask("place.get", {"box": self.name, "path": path})
        self.read_cut = reply.get("cut")
        return reply["content"]

    read_cut: str | None = None

    async def network(self, outbound: str, allow_net: list[str] | None = None) -> Result:
        """Replaces the egress policy: ``"disabled"``, or ``"enabled"`` with the ``allow_net`` list.
        Enabled with no list is the open internet and waits for the person's yes."""
        return _result(await _ask("place.net", {"box": self.name, "outbound": outbound, "allow_net": allow_net}))

    async def logs(self, tail: int = 200) -> str:
        return (await _ask("place.logs", {"box": self.name, "tail": tail}))["output"]

    async def inspect(self) -> str:
        """``boxlite inspect`` as JSON text: state, cpus, memory, network policy."""
        return (await _ask("place.inspect", {"box": self.name}))["output"]

    async def stats(self) -> str:
        return (await _ask("place.stats", {"box": self.name}))["output"]

    async def top(self) -> str:
        """Live guest executions as JSON text; each ``execution_id`` goes to ``kill`` or ``signal``."""
        return (await _ask("place.top", {"box": self.name}))["output"]

    async def kill(self, execution: str) -> None:
        await _ask("place.kill", {"box": self.name, "execution": execution})

    async def signal(self, execution: str, number: int) -> None:
        await _ask("place.signal", {"box": self.name, "execution": execution, "signal": number})

    async def start(self) -> None:
        await _ask("place.start", {"box": self.name})

    async def stop(self) -> None:
        await _ask("place.stop", {"box": self.name})

    async def restart(self) -> None:
        await _ask("place.restart", {"box": self.name})

    async def down(self) -> None:
        """Stops the box, removes it and forgets it."""
        await _ask("place.down", {"box": self.name})
