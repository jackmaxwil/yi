---
version: 0.1489.0
issue: Closes #2998
raise: tests +17
---
`kernel_across_sessions::a_walled_worker_naming_ipython_keeps_the_kernel_boundary` failed on some CI runners on both tries. Where Yi's sandbox is unavailable (every Linux test binary, which sets no `__contain` wrapper) it looked for the walled worker's refusal in `family::recent_entries`, the stuck classifier's newest-three window. Since the final answer gained its `answer_projection` record, a worker's turn ends with that record, and the tree capture after its ipython call appends a `tree_snapshot` record from its own thread; whenever the capture landed before the read, the tool result carrying "ipython is unavailable to a walled session here" was fourth and out of the window. The test now reads the worker's tool result for its ipython call. The worker still refuses, so no production code changed.
