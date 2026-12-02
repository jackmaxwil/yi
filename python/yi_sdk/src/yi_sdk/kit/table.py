#!/usr/bin/env python3
"""A first-match table of named rules and its refute pass: the shape the bots' policy takes."""


class Table:
    """Rows are `(name, when, *out)`, `when` a test over the caller's facts. Invariant: the first row whose test holds
    decides, so a row's place is part of its meaning, and a name is unique so turning one row off turns off one."""

    def __init__(self, name, rows):
        rows = tuple(rows)
        names = [row[0] for row in rows]
        if len(set(names)) != len(names):
            raise ValueError(f"table {name}: a row name appears twice in {names}")
        self.name, self.rows = name, rows

    def first(self, facts, off=""):
        """The first row whose test holds over `facts`, the row named `off` skipped; None when none holds."""
        return next((row for row in self.rows if row[0] != off and row[1](facts)), None)

    def refute(self, check):
        """The names of rows nothing needs: `check(off)` runs the caller's cases with row `off` switched off and returns
        their failures, and a row whose switching off fails none is one no case holds the table to."""
        return [row[0] for row in self.rows if not check(row[0])]
