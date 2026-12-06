---
version: 0.1301.0
growth: +61 src lines the picker's own order, one config leaf and one bounded bonus term
raise: crate tui +54, crate types +4, tests +132, comments +3
shares: #2656 it appends one row to the settings table and regenerates the reference, lines #2656 leaves alone
---
`/model` now recommends the models you picked last. Each pick is written to `models.recent`, newest first and at most eight, and the next session's picker lists them above the rest of the catalog. A typed query ranks a recent model by up to one word-boundary bonus, so a near tie goes to the model used a moment ago and a clearly better match still wins. Before this the picker's order was the session's own picks only, and the fuzzy score ignored them, so a fresh session offered the catalog alphabetically.

ledger+: TUI | `/model` lists the models picked in earlier sessions first, newest first, from `models.recent`, and a typed query ranks a recent model above a stranger within one word-boundary bonus (`model_picker::a_pick_is_remembered_for_the_next_session`, T0; `model_picker::recency_lifts_a_worse_match_over_a_stranger`, T0)
