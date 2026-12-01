---
version: 0.1192.0
decisions: D640
shares: #2474 both add settings tabs and slash rows in console settings.rs, app/settings.rs and the daemon method table; the edits are additive in different match arms and merge by hand
shares: #2473 one module line in runtime/lib.rs
shares: #2471 one module line in runtime/lib.rs and one method arm in acp/daemon.rs
shares: #2446 one module line in types/lib.rs
shares: #2442 one module line in runtime/lib.rs
shares: #2434 one-line module and variant additions in console app.rs, model.rs and tui app.rs, input.rs, lib.rs, port.rs; different features
shares: #2490 both edit cli/src/plugin.rs, console model.rs and runtime/lib.rs additively; this branch deletes console app/settings/mcp.rs, so #2490's two lines there move to the settings MCP tab when it lands second
shares: #2489 one-line additions in console model.rs; different features
shares: #2483 one module line in runtime/lib.rs and one method arm in acp/daemon.rs
issue: Refs #2271, Refs #2285
growth: +2230 one runtime core and one row type serve four surfaces, plus a shared four-step add-server walkthrough (tui/wizard.rs) that both terminal UIs reuse; the old MCP bottom page, its console pane and their tests were deleted first and the console tabs reuse tui/manage.rs so no logic is written twice
decision: yi mcp add, remove, enable and disable write ~/.yi/mcp.json and ./.mcp.json, amending D358's "no yi mcp verb writes it" | the Plugins and MCP tabs, /plugins, /mcp and the CLI need one writer, and the model's own reach is unchanged because the read gate still refuses the file and a contained bash cannot write the home directory | reversible via deleting the four verbs in crates/mcp-cli/src/edit.rs and lib.rs
ledger=: plugins and MCP management | 17.4 | core | M | M | Plugins and MCP tabs in the console and desktop settings, one page in the solo TUI, /plugins and /mcp in chat, yi mcp add, remove, enable and disable and yi plugin update, over one runtime core (`mcp_cli::disabled_server_is_refused_by_connect`, T2)
cut: crates/console/src/app/navigator.rs | let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true); | the palette's mcp command now opens the settings MCP tab
cut: crates/console/src/app/settings/mcp.rs | pub(in crate::app) fn page_key(&mut self, outbound: &crate::client::Outbound, key: KeyEvent) { | the console MCP pane is replaced by the settings MCP tab
cut: crates/console/src/settings.rs | settings.tab != SESSION && settings.tab != KEYS && settings.rows.is_none() | the tab strip and tab count now include Plugins and MCP
cut: crates/console/tests/mcp.rs | fn row(name: &str, transport: &str, state: Option<&str>, tools: Option<usize>) -> McpRow { | tests of the deleted MCP pane; the tab's behaviour is covered in settings/ext.rs tests
cut: crates/mcp-cli/src/config.rs | fn config_sources(home: &Path) -> impl Iterator<Item = (&'static str, PathBuf)> { | entry resolution now refuses a disabled entry before building the spec
cut: crates/tui/src/input.rs | Bottom::Mcp(page) if page.is_busy() => self.bottom = Some(Bottom::Mcp(page)), | the MCP bottom page variant is replaced by the Plugins and MCP page
cut: crates/tui/src/mcp.rs | self.bottom = Some(crate::app::Bottom::Mcp(Box::new(McpPage::open( | the MCP-only bottom page is replaced by tui/manage.rs, which lists plugins and servers
cut: crates/tui/tests/mcp.rs | server("docs", "http", Some("unauthorized"), None, true), | tests rewritten against the new page and its walkthrough
cut: skills/yi/mcp/SKILL.md | Servers come from `~/.yi/mcp.json`, `.mcp.json`, `.vscode/mcp.json` and `.cursor/mcp.json`, in that order. The glyph is the session state: `●` live, `!` login needed or expired, `◌` no session yet, `✕` disabled in its file. The tools column is `—` until a probe has connected the server. | the skill described the deleted page and is rewritten for the tab, slash and verbs
raise: crate acp +83, crate cli +12, crate console +533, crate mcp-cli +404, crate runtime +376, crate tui +688, crate types +139, tests +516, comments +35
---
Plugins and MCP servers are now managed from the settings. The console settings pane has Plugins and MCP tabs (the last two, reached with ← and →), the desktop settings pane has matching tabs, and the solo TUI opens one page for both with /plugins and /mcp. Each lists the pinned programs and the configured servers with their state, and works them by key or mouse: install, update, remove, add a server by URL, command or JSON, enable or disable one server, probe, restart, log in and out, open its file. Removing, and anything that starts a program on this machine, asks once. /plugins and /mcp with words run the same verbs in a chat, and yi mcp gains add, remove, enable and disable, yi plugin gains update. A disabled server is refused by connect with the enable command named. Rows never show env values or a URL's query. The old MCP bottom page and console pane are gone.
