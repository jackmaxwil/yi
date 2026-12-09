"""yi: plans as programs. ``help(yi.Plan)`` is the place to start.

    Plan      open, attach to or resume a plan; declare todos; run a scheduler
    Todo      one todo's ops: start and done (your own), fail, retry, block, cancel, result;
              the engine starts, submits and accepts a delegated one
    Run       a scheduler's lease: outcome, status, stop; launch and settle for shapes
    contract  group cmd, schema and example items into what ``done`` verifies
    Writer    a child that changes files behind a wall; Reader, one that only answers
    in_order  the default shape; fork_join and scatter are the other two (``help(yi.shapes)``)
    review_pod  a recipe: readers, then an arbiter whose command decides (``help(yi.recipes.review_pod)``)
    recipes   whole pieces of work as one call: ``await yi.recipes.do(task)`` (``help(yi.recipes.tasks)``)
    mail      send, request and inbox: messages between family members (``help(yi.mail)``)
    watch     durable multi-hour watchers: create, list, show, check, cancel (``help(yi.watch)``)
    tools     this session's own tools from a cell: ``await yi.tools.grep(pattern=...)``
    browser   pages in the page engine, any CDP lever: ``await yi.browser.open(url)``
    boxlite   hardware-isolated microVMs the host starts and owns: ``await yi.boxlite.run(image)``
    place     one address for where work runs: ``await yi.place.open("run://local/boxlite/alpine")``

The host decides everything: admission, step legality, verification. A refusal
raises ``PlanError`` (``Refused`` and ``Stale`` from ``done``, ``SpecDrift`` from
a changed redeclaration, ``RunActive`` from a second scheduler, ``Geometry`` from a
shape that will not schedule the plan as declared). Each cell's
source is recorded in the plan before its first effect and is never run again.

    from yi import Plan, contract, cmd
    plan = await Plan.create("ship logrotate-lite", request_id="create-01")
    await plan.todo(key="freeze", accept=contract(cmd("make -s check", critical=True)))
    run = await plan.run(budget="2h")
"""
from .contract import cmd, contract, example, schema
from .plan import Plan, PlanError, Refused, Run, RunActive, SpecDrift, Stale, Todo, in_order
from . import bang, boxlite, browser, mail, place, recipes, shapes, tools, watch
from .mail import HopLimit
from .recipes.review_pod import review_pod
from .roles import Reader, Writer, verify_quotes
from .shapes import Geometry, fork_join, scatter

__all__ = [
    "Plan",
    "Todo",
    "Run",
    "in_order",
    "fork_join",
    "scatter",
    "review_pod",
    "verify_quotes",
    "mail",
    "recipes",
    "watch",
    "tools",
    "browser",
    "boxlite",
    "place",
    "contract",
    "cmd",
    "schema",
    "example",
    "Writer",
    "Reader",
    "PlanError",
    "Refused",
    "Stale",
    "SpecDrift",
    "RunActive",
    "HopLimit",
    "Geometry",
]
