---
version: 0.1602.0
issue: Refs #2416
raise: tests +90, comments +4, crate runtime +23
ledger+: `Tree`: fork, check, merge and rewind files from the kernel | a tree folded into the one it was copied from is measured from the files it was handed, uncommitted ones included, so an edit to an uncommitted line lands (`tree_verbs::an_edit_to_an_uncommitted_line_folds_back_into_the_tree_it_was_cut_from`, T1)
---
`rlm.tree().merge(f)` lands an edit to a line nobody had committed. A merge was measured from the commit both trees stood on, so uncommitted lines read as added on both sides and any change to one conflicted with itself. `yi.recipes.answer_review` on uncommitted work answered `not fixed: it conflicted on …` every time for that reason, and so could every recipe that writes a copy an edit (`fix`, `feature`, `sweep`, `remove`, `unblock`). A tree merged back into the one it was copied from is now measured from the files it was handed. Merged anywhere else it is still measured from its commit, so it brings the work of the tree between them.
