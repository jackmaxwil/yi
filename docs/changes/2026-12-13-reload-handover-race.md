---
version: 0.1482.0
issue: Closes #2987
raise: tests +10
---
`serve_handover::each_reload_form_loads_again_on_a_server_whose_file_is_unchanged` hung to nextest's 60 s kill about one run in twenty under CPU load, and failed a PR's test gate on both tries. It sent `/reload all` without reading the answer and then waited 60 s for the old server to exit. The `session/resume` before it answers from disk while the restarted worker still builds the session, and the server refuses a move onto an unchanged file while any session is still starting, by name, and keeps serving. The test now reads the answer, sends `/reload all` again while it says `is still starting` (as its `/reload project` step already did), and asserts the move before it waits for the old server to exit. The server's refusal is the designed behaviour, so no production code changed.
