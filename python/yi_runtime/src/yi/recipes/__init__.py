"""Recipes: whole arrangements over the shapes' pieces, versioned in the tree (plan section 8.4).

``review_pod`` is a plan shape; the rest are calls (``help(yi.recipes.tasks)``), built from the
bounded steps in ``yi.recipes.atoms``.
"""
from .tasks import answer_review, bisect, do, feature, fix, investigate, refute, remove, result, sweep, unblock

__all__ = ["answer_review", "bisect", "do", "feature", "fix", "investigate", "refute", "remove", "result", "sweep", "unblock"]
