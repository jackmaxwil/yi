---
version: 0.1536.0
decisions: D898
issue: Closes #3043
cut: desktop/crates/panes/src/compact.rs | fn quiet(look: &Look<'_>, kind: PaneKind, opens: bool) -> El { | All has no dim "Nothing to show yet" rows; every panel is a tile, as the owner asked
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
decision: a phone's All is one grid holding every panel, with no section headings; an empty panel says why inside it and offers the one action that fills it | the owner wants every panel live to dogfood from the phone, and asked for the "Nothing to show yet" and "on a Mac" headings to go | put back the partition by has::shows and the LACKS headings in compact::all
ledger+: desktop app | a phone's All tiles every panel in one grid (live ones first) and reads the host's log, containers and services while it shows, so their tiles carry the host's numbers; a panel only the Mac app fills says "Open Yi on your Mac" in its own line; an empty Code picks a file from Files, an empty Agents begins the ask in the chat, an empty IPython runs code that starts the chat's Python session (`root::tests::all::every_panel_the_host_serves_is_a_tile_on_all`, `root::tests::all::all_reads_the_host_feeds_its_tiles_speak_for`, `root::tests::all::an_empty_ipython_runs_code_to_start_its_kernel`, T0)
---
A phone's All screen is now one grid of tiles, every panel in it. Panels with something in
them come first, then the empty ones, then those only the Mac app fills, which say "Open Yi on
your Mac" in their own line. The section headings are gone, and the Hosts row scrolls with the
grid instead of sitting over it. All reads the host's worker log, containers and services while
it shows, so Logs, Containers and Daemons tiles carry real numbers before their panels are ever
opened. An empty panel says why and offers one action: Code picks a file from Files, Agents
begins an ask for an agent in the chat's composer, and IPython runs a first cell that starts
the chat's Python session.
