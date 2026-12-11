---
version: 0.1408.0
decisions: D858
issue: #2766
decision: a remote home names its own checkout: before the console opens on a host, the client asks that host's daemon `_yi/workspaces` over the same ssh link and opens in the path its `~/.yi/workspaces.json` maps the checkout's workspace id to, so `--on HOST` needs `--cwd` only on first use; a first `--on HOST --cwd PATH` in an unbound checkout asks "Bind this checkout to PATH on HOST? [y/N]" and a yes records the id on both machines (`_yi/workspaces` with `record`); an unbound checkout whose `origin` matches a checkout the host holds is offered that checkout once, and a no binds it `local` so the offer never returns; a host that cannot be reached refuses and starts nothing on this machine; a daemon that answers `_yi/workspaces` with an error is named as older than the client, with `ssh HOST yi update` | the binding said which machine but not where on it, so `--on` still needed the host's path typed every time, and an origin match is only a hint that must never bind on its own; asking the host keeps the path where the checkout is, adds no second connection (the ssh control master is reused), and is additive under the `_yi/*` revision list | reversible by restoring the `--cwd` requirement in `inert_flags` and the console's refusal of a bound remote home; `_yi/workspaces` is additive and unread then
ledger~: workspace binding | bare `yi` in a checkout bound to another host refuses by name instead of opening locally | bare `yi` in a bound checkout joins its home over ssh and opens in the home's own checkout (`bind_remote::bare_yi_in_a_bound_checkout_joins_its_home_in_the_homes_checkout`), a first `--on HOST` asks once before binding and a matching `origin` only proposes (`bind_remote::a_matching_origin_proposes_once_and_binds_only_on_yes`), and an unreachable home starts nothing here
raise: crate acp +23, crate cli +89, crate console +54, crate runtime +31, crate types +28, tests +292, comments +7
growth: +225 the client side is one function in the cli's bind module that asks, offers and records (95 lines), the one-request `ask` over a link in the console client with its two failure kinds (54), the daemon's `_yi/workspaces` handler (21), the runtime's listing, origin and record (31), and the three wire shapes (28); weighed for deletion: a second ssh command (`ssh HOST yi bind --show`) for the listing, which would need its own output format and a second connection, and the separate offer when the host is unreachable (design 6.2's "start a local session instead?"), not built because refusing is the default it names
shares: #2814 daemon upgrade and removal: it adds verbs and flag rows to the command table, completions, reference page and test registry; this change adds none of those rows and touches only the cli test registry, on another line
shares: #2817 host pairing: it edits the daemon's method table, the argument parser, the console launch and the command table; this change adds the `_yi/workspaces` arm, drops one `--cwd` refusal and replaces the `remote` line before the console socket, on other lines
shares: #2822 relay: it stacks on host pairing (#2817), so it carries the same daemon method table, parser, console launch and command table edits named on that line; this change adds only the `_yi/workspaces` arm and the binding lookup before the console opens, on other lines
shares: #2823 host file: it stacks on host pairing (#2817), so it carries the same daemon method table, parser, console launch and command table edits named on that line; this change adds only the `_yi/workspaces` arm and the binding lookup before the console opens, on other lines
---
Bare `yi` in a bound checkout now joins its home, with no flag.

The console asks the home which checkouts it holds (`_yi/workspaces`, over the same ssh link the
console then uses) and opens in the home's own checkout of this workspace. So `yi --on forge` needs
`--cwd` only the first time: `yi --on forge --cwd /srv/yi` asks "Bind this checkout to /srv/yi on
forge? [y/N]", and a yes records the workspace id in both checkouts and on both machines. After that,
bare `yi` is enough.

When a checkout has never been bound and forge already holds a checkout with the same `origin`, the
first `yi --on forge` offers it: "forge has a checkout of this repository at /srv/yi (workspace …).
Bind this checkout to it? [y/N]". A yes adopts forge's id; a no binds this checkout to this machine,
so it is never asked again. Nothing binds without a yes.

A home that cannot be reached says so and starts nothing here: "forge is not reachable (…), and
nothing was started here; yi --on local opens this machine's daemon". A home running a yi from before
bindings answers the question with an error, and the client says so: "forge did not list its
checkouts (…); a daemon older than this yi has no _yi/workspaces: ssh forge yi update".
