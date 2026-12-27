---
version: 0.1401.0
decisions: D853
issue: #2766
decision: a checkout's home is a stored Binding, never a derived value: the checkout keeps a random 32-hex workspace id (`git config --local yi.workspace`, `.yi/workspace` outside git), the client keeps `~/.yi/bindings.json` mapping each id to `local` or a host name, and each daemon keeps `~/.yi/workspaces.json` mapping each id it is home to onto its checkout path; bare `yi` joins the binding's home, an unbound checkout joins this machine's daemon, `--socket` names a daemon outright, and a checkout bound to another host refuses on this machine rather than opening locally; two clones are two workspaces until one adopts the other's id with `yi bind <home> <id>`; a Host is the name that keys the binding and, once remote attach lands, the `hosts` config entry it dials | this repository alone has two remotes and several clones on one machine, so an origin URL or a path cannot say which daemon owns a checkout's sessions; a named home that falls back to this machine would start a second session tree for one workspace, which the hosts design forbids (a named host fails closed) | reversible by deleting `yi bind`, the binding check in `run_console_command` and the two files; no session or ledger shape changed
ledger=: workspace binding | 17.2 | core | M | S | `yi bind HOST|local` stores a random workspace id in the checkout and names its home in `~/.yi/bindings.json`; bare `yi` in a checkout bound to another host refuses by name instead of opening locally, and an unbound checkout opens on this machine's daemon as before (`bind_home::a_console_in_a_checkout_bound_elsewhere_refuses_and_an_unbound_one_opens`, T2)
raise: crate cli +128, crate runtime +181, crate types +81, tests +227, comments +18
growth: +389 the id, its two files and their lock are one runtime module (181 lines), the verb with its three outputs is one cli file (113), the four serialized shapes are yi-types (81), and the console check and flag rows are the rest; weighed for deletion: a `--json` form of `yi bind --show` (not built: no reader yet), a per-file lock beside each JSON file (one lock covers both, since `yi bind local` writes both), and a separate `.yi/workspace` reader for git checkouts (git config alone, so linked worktrees share the id with no file in the tree)
shares: #2660 it and this change each add a verb or flag row to the command table, completions and reference page; different rows
shares: #2688 it and this change each add rows to the command table, completions, reference page and the crate and test module registries; different rows
shares: #2705 it adds a module line to the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2726 it adds runtime module lines and a round-trip test; this change adds `workspace` and two other round-trip tests, on other lines
shares: #2728 it adds module lines to the runtime and types crate roots and the runtime test registry; this change adds `workspace`, on other lines
shares: #2729 it adds a module line to the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2730 it adds a module line to the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2736 it edits the argument parser and console launch; this change adds one `--show` arm and one binding check before the console socket
shares: #2741 it edits the console launch and adds runtime modules; this change adds one binding check before the console socket and `workspace`
shares: #2748 it adds host config and runtime modules; this change adds the binding a host name keys, in its own `workspace` modules
shares: #2778 it adds a verb row to the command table and reference page; this change adds `bind`, on another row
shares: #2782 it adds a test module line to the cli test registry; this change adds `bind_home`, on another line
shares: #2793 it adds a module line to the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2799 it edits the argument parser and adds runtime and types modules; this change adds one `--show` arm and `workspace` modules
shares: #2800 it edits the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2801 it edits the console launch for a remote home; this change adds the binding check that decides the home, before the socket
shares: #2802 remote attach: it adds `--on` and the ssh dial; this change adds the binding `home()` it reads and the refusal its dial replaces
shares: #2804 it adds a test module line to the cli test registry; this change adds `bind_home`, on another line
shares: #2805 it adds a module line to the runtime crate root and test registry; this change adds `workspace`, on another line
shares: #2806 it adds verbs, flags and a console change; this change adds `bind`, `--show` and the binding check, on other lines
shares: #2807 it adds the `daemon send` verb and flags; this change adds `bind` and `--show`, on other rows, and daemon send reuses `yi bind local <id>` on the host
shares: #2808 it adds a test module line to the cli test registry; this change adds `bind_home`, on another line
shares: #2809 it adds verbs, flags and a console change; this change adds `bind`, `--show` and the binding check, on other lines
shares: #2810 it adds a test module line to the cli test registry; this change adds `bind_home`, on another line
shares: #2811 version handshake: it adds verbs, flags and a console check; this change adds `bind`, `--show` and the binding check, on other lines
---
A checkout now has a home, stored rather than guessed.

`yi bind forge` gives the checkout a random workspace id, kept in its own git config, and records on
this machine that the workspace lives on `forge`. `yi bind local` says it lives here, and this
machine's daemon also learns where the checkout is. `yi bind --show` (or bare `yi bind`) prints the
id, the home, and this machine's checkout for it.

Bare `yi` reads the binding. An unbound checkout opens on this machine's daemon, as before. A checkout
bound to another host does not open here: it says `this checkout's home is forge (~/.yi/bindings.json)`
and that `yi bind local` works here instead. Joining that home over ssh is remote attach (#2764); until
it lands, refusing is the only answer that does not start a second session tree for one workspace.

Two clones of one repository are two workspaces, even with the same origin. To make them one, run
`yi bind --show` in the first and `yi bind <home> <id>` in the second; the reply names the id it
replaced. Linked worktrees, which is what lanes are, share their checkout's id through git's common
config, so a lane joins the same home as the checkout it came from.

Not here, and waiting on remote attach (#2764): `yi --on HOST` binding on first use after one
question, and the proposal when HOST already has a checkout with this origin. Both need to ask the
other machine what it holds. No code path binds from a remote URL, so nothing can bind silently.
