---
version: 0.1399.0
decisions: D848, D849
issue: Closes #2739
growth: +3109 the place broker, the Hosts card (TUI hostcard.rs, the shared place_state shape, Desktop hosts pane and source), (place.rs and its spec, serve and lane modules, about 1,315 new lines), the runtime tag on `Image` and the `run://` address in node.rs, the routing of a placed command in jobs.rs, the `hosts` config key. Weighed and left out: a boxlite crate or SDK (a `*-sys` dependency the deny list bans), a trait object per runtime (a field on `Image` and one branch in `Container::up` is smaller), reusing the browser plugin's judge-the-argv path (see the decision)
decision: microVMs are started and owned by a broker in the host, reached by typed `place.*` verbs, never by a cell running `boxlite` or a model's shell text being judged | the owner, 2026-12-06, on the first design that copied the agent-browser plugin: "dont do the same way as browser plugin. proposer a stronger architecture"; `boxlite info` fails under Seatbelt (`sysctl kern.hv_support` is denied), and a yes on a program name covers every flag, mount and port the table did not foresee | delete `place.rs`, `place/`, the `place.*` rows in `wall/table.rs` and the `register` call in `wiring.rs`; `boxlite:` tags then parse to nothing
decision: one place spelling, `run://<host>/<runtime>/<image>` with the runtime docker or boxlite, `container:<image>` and `boxlite:<image>` kept as its local forms, and a remote host reached over ssh from the `hosts` config | the owner, 2026-12-06: "yi should have a seamless experience switching its runtime from different daemon hosts ... execute on different hosts and/or in the boxlite vm or in docker" | delete `parse_address` and the `hosts` key; the two tags keep working
cut: none crates/runtime/src/place.rs
cut: none crates/cli/src/args.rs
cut: none crates/runtime/src/node.rs
shares: #2741 both add arms or rows to YI_DESIGN.md, args.rs, commands.rs, input.rs and 4 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2740 both add arms or rows to config.md, input.rs, lib.rs, port.rs; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2737 both add arms or rows to YI_DESIGN.md, args.rs; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2736 both add arms or rows to YI_DESIGN.md, main.rs; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2730 both add arms or rows to cell.rs, input.rs, lib.rs, port.rs and 2 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2729 both add arms or rows to YI_DESIGN.md, cell.rs, config.rs, input.rs and 8 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2728 both add arms or rows to cell.rs, input.rs, jobs.rs, lib.rs and 5 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2726 both add arms or rows to cell.rs, input.rs, lib.rs, main.rs and 4 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2724 both add arms or rows to YI_DESIGN.md, args.rs; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2705 both add arms or rows to cell.rs, input.rs, lib.rs, port.rs and 2 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2697 both add arms or rows to cell.rs, config.md, config.rs, jobs.rs and 6 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2692 both add arms or rows to config.md, config.rs, lib.rs, settings.json and 2 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2691 both add arms or rows to config.md, config.rs, jobs.rs, settings.json and 2 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2688 both add arms or rows to YI_DESIGN.md, args.rs, cell.rs, deny.toml and 5 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2660 both add arms or rows to YI_DESIGN.md, args.rs, config.md, config.rs and 4 more; both add to the same lists and tables, and whichever lands second rebases over the other
shares: #2656 both add arms or rows to config.md, settings.json, settings.rs; both add to the same lists and tables, and whichever lands second rebases over the other
ledger=: place broker | 9.2 | optional | M | M | a cell starts, runs commands in, copies files to and from, limits the network of and removes a microVM with `yi.boxlite`; the host starts it, asks the person before a box gets the open internet, a published port, more than 4 cpus or 4096 MiB or another machine (yolo skips the ask), and removes every box when the session ends or a later session finds its owner dead (`place::tests`, T1; `a_real_microvm_runs_a_command_moves_a_file_through_tmp_and_goes_away`, T2 when boxlite answers)
ledger=: isolation boxlite | 9.2 | optional | M | M | `--isolation boxlite:<image>` and `rlm.run(isolation="boxlite:<image>")` run a root's or a child's bash, checks and cells in a microVM over its lane, merged like a worktree, the box gone with the child (`node::a_boxlite_child_runs_bash_in_a_vm_and_merges_like_a_worktree`, T2 when boxlite answers)
ledger=: hosts | 9.2 | optional | L | M | `hosts` in config names machines a box may start on over ssh (`yi.boxlite.run(on="build1")`, `yi.place.open("run://build1/boxlite/<image>")`); the key never reaches an ssh command line (`place::tests::a_box_on_a_configured_host_starts_over_ssh_with_its_key_on_stdin_and_goes_away_there`, T1 over a fake ssh)
raise: crate runtime +2470, crate tools +83, crate types +96, crate tui +469, tests +880, comments +42
---
Yi can now run work in a microVM. A new `yi.boxlite` in the kernel starts a box from any image
(a Kali box works), runs commands in it, copies files in and out, limits its network and removes it,
and `yi.place.open("run://<host>/boxlite/<image>")` is the one address for where a box starts.
`--isolation boxlite:<image>` and `rlm.run(isolation="boxlite:<image>")` put a root or a child in a box
over its lane, the way `container:<image>` does in docker.

The boxlite program runs from the host, outside the cell's sandbox, which cannot start a VM. A cell
never names a program, a flag or a host path: it sends a typed request, and the host asks the person
before a box gets more than the default. Every box is removed with its session.

`/host` draws a Hosts card in the TUI (one band per machine, its boxes under it, the default marked) and `/host <name>` picks where new boxes start; Yi Desktop has a matching Hosts pane. Both read the `box.json` each live box keeps under `~/.yi/place/`. Not done here: a status row in the TUI naming the place, buttons on the Desktop pane's rows (it is read-only), and a run against a real second machine
(the ssh path is tested against a fake `ssh` and a fake remote `boxlite`, since ssh to localhost is
refused on the machine this was built on). 
