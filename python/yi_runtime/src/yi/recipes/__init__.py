"""Recipes: whole pieces of work as one call, built from the bounded steps in ``yi.recipes.atoms``.

``do`` picks the recipe from what it is given; each of the others is one of them by name
(``help(yi.recipes.tasks)``). ``review_pod`` is a plan shape (plan section 8.4).

    r = await yi.recipes.do("rotate() drops the last line when size is 0")
    r.summary, r.claims, r.left
"""
from .tasks import answer_review, bisect, do, feature, fix, investigate, refute, remove, result, sweep, unblock

__all__ = ["answer_review", "bisect", "do", "feature", "fix", "investigate", "refute", "remove", "result", "sweep", "unblock"]
