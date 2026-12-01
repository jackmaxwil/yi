---
version: 0.1183.0
decisions: D636
issue: Closes #2447
shares: #2442 in crates/types/src/config.rs and settings.json this rewords one doc comment and the node.slots help line; that pull request adds lines elsewhere in both
shares: #2434 in crates/types/src/config.rs and settings.json this rewords one doc comment and the node.slots help line; that pull request adds lines elsewhere in both
shares: #2490 in crates/types/src/config.rs and settings.json this rewords one doc comment and the node.slots help line; that pull request edits other lines
shares: #2446 in crates/types/src/config.rs and docs/YI_DESIGN.md this rewords one doc comment and the node admission bullet and table cell; that pull request edits other lines
shares: #2377 in docs/YI_DESIGN.md this rewrites the node admission bullet in section 9 and one table cell; that pull request edits other sections
decision: Kernel admission is unbounded unless the config sets node.slots, and the node card's slots size only the warm check pool | the computed cores-less-one clamp of 1 to 8 left a root session with seven sibling lanes unable to boot a kernel, and a card already on disk holds that 8 where it cannot be told from an owner's edit | pass the card's slots back into node::admit in kernel.rs. Amends D285
cut: none crates/runtime/src/node.rs
cut: none crates/runtime/tests/node.rs
ledger~: node card, kernel admission, container placement | every live kernel holds one of the card's slots, taken before | with `node.slots` unset no kernel is bounded or waits, the card's own `slots` sizing only the warm check pool; with it set, every live kernel holds one of its slots, taken before
ledger~: node card, kernel admission, container placement | `node.slots`/`node.isolation` in config over it; | `node.slots`/`node.isolation` in config over it (`node::without_node_slots_in_config_no_kernel_ever_waits`);
raise: crate runtime +16, tests +66
---
A kernel boot no longer waits for a free slot by default. Before, every machine capped its live kernels at the cores less one (at most 8), and a session beside seven other lanes could not run a cell. Now the cap is the `node.slots` key in config and nothing else: set it and the wait, its notice naming each holder and a family's shared slot work as before; leave it unset and a boot takes no slot and never waits. The `slots` in `~/.yi/node.json` still sizes the pool of warm check directories, which is disk, not kernels. The host-room check on new children (load, memory, disk) is unchanged.
