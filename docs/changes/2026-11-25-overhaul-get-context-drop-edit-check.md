---
version: 0.1189.0
decisions: D639
issue: Closes #2405
growth: +635 overhauling `get_context` into a scoped multi-signal packet builder (`paths`, `symbols`, `include`, `budget`, `--uses`, `--affected`, `--recall`/`doc_mentions`, `bodies`, coalesced `partition slices` in `ContextValue`, prioritized skeleton heads) and granting it to `Role::Supervisor` and `Role::Worker`. Deleted ~360 lines of noisy post-edit ripwire checks (`CheckLayer`, `post_edit_checks`, `IN_FLIGHT`, `edit-check-*` parsing) to offset the new context layers; +58 of it names every cut the new layers make (target files, recall, packed bodies, slices, missing paths, uses absent) at the cut, per loud caps
decision: Overhaul `get_context` into a scoped, multi-signal context packet builder (`paths`, `symbols`, `include`, `budget`, `--uses`, `--affected`, `doc_mentions`, `bodies`, `partition slices` in `ContextValue`) and grant `get_context` by default to `Role::Supervisor` and `Role::Worker` (amends D334) | parents and supervisors lacked a scoped way to assemble tight `local://path#Lstart-end` child partitions without blind re-reads, while `get_context` ignored `task` when ranking skeletons, discarded ripwire's doc mentions and type uses, and dumped repo-wide git churn | revert `orient.rs`, `ripwire.rs`, `tool_value.rs`, and `subagent/reader.rs`
ledger~: `get_context` orientation packet | skeletons ranked by `symbol`, then change heat, then name | skeletons ranked by `task` hits, then `symbol`/`symbols`, then change heat, then name, scoped to `paths` when given, with `include` (`bodies`, `tests`, `docs`, `heat`, `issues`), `budget`, `--uses`, `--affected` tests, `doc_mentions`, `deny_read` filtering on ripwire output, and `local://path#Lstart-end` partition slices in text and `ContextValue` (`orient::type_uses_affected_tests_and_slices_reach_packet_and_program_value`, `orient::paths_scopes_skeletons_to_requested_directories_and_files`, `orient::deny_read_hides_walled_paths_from_ripwire_layers_and_slices`); `Role::Supervisor` and `Role::Worker` receive `get_context` by default
cut: crates/tools/src/hashline/edit.rs | fn post_edit_checks( | post-edit ripwire contract checks removed as noise (amends D368)
cut: crates/tools/src/ripwire.rs | pub(crate) struct CheckLayer { | post-edit ripwire contract checks removed as noise (amends D368)
cut: none crates/tools/src/orient.rs
cut: none crates/tools/tests/hashline_patcher.rs
cut: none crates/tools/tests/tools.rs
cut: none crates/tools/tests/orient.rs
cut: none skills/yi/get-context/SKILL.md
shares: #2377 disjoint edit adding get_context to supervisor tools and opening orientation line
raise: crate runtime +2, crate tools +617, crate types +16
---

`get_context` is overhauled into a scoped context packet builder for parents and children: `paths` scopes skeletons to a directory or file set, and one directory in `paths` also runs the task map's ripwire inside it, `symbols` batches callers/callees with ripwire `--uses`, task-map hits rank file skeletons ahead of git heat, `include` opts into `bodies`, `tests` (`--affected`), `docs` (`--recall`), `heat`, and `issues`, and `budget` bounds the rendered packet (a third of it per layer, with a notice at the cut). Focused calls omit repo-wide git churn by default, filter every ripwire path against `deny_read`, and emit `partition slices` (`local://path#Lstart-end`) in both text and `ContextValue` (`slices`, `tests`, `docs`) for child `partition=[...]`. `Role::Supervisor` and `Role::Worker` receive `get_context` by default.
