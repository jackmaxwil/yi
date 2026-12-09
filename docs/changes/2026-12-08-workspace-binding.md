---
issue: #2766
decision: a checkout's home is a stored Binding, never a derived value: the checkout keeps a random 32-hex workspace id (`git config --local yi.workspace`, `.yi/workspace` outside git), the client keeps `~/.yi/bindings.json` mapping each id to `local` or a host name, and each daemon keeps `~/.yi/workspaces.json` mapping each id it is home to onto its checkout path; bare `yi` joins the binding's home, an unbound checkout joins this machine's daemon, `--socket` names a daemon outright, and a checkout bound to another host refuses on this machine rather than opening locally; two clones are two workspaces until one adopts the other's id with `yi bind <home> <id>`; a Host is the name that keys the binding and, once remote attach lands, the `hosts` config entry it dials | this repository alone has two remotes and several clones on one machine, so an origin URL or a path cannot say which daemon owns a checkout's sessions; a named home that falls back to this machine would start a second session tree for one workspace, which the hosts design forbids (a named host fails closed) | reversible by deleting `yi bind`, the binding check in `run_console_command` and the two files; no session or ledger shape changed
ledger=: workspace binding | 17.2 | core | M | S | `yi bind HOST|local` stores a random workspace id in the checkout and names its home in `~/.yi/bindings.json`; bare `yi` in a checkout bound to another host refuses by name instead of opening locally, and an unbound checkout opens on this machine's daemon as before (`bind_home::a_console_in_a_checkout_bound_elsewhere_refuses_and_an_unbound_one_opens`, T2)
raise: crate cli +127, crate runtime +181, crate types +81, tests +227, comments +18
growth: +389 the id, its two files and their lock are one runtime module (181 lines), the verb with its three outputs is one cli file (113), the four serialized shapes are yi-types (81), and the console check and flag rows are the rest; weighed for deletion: a `--json` form of `yi bind --show` (not built: no reader yet), a per-file lock beside each JSON file (one lock covers both, since `yi bind local` writes both), and a separate `.yi/workspace` reader for git checkouts (git config alone, so linked worktrees share the id with no file in the tree)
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
