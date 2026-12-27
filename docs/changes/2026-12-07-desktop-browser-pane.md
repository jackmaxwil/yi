---
version: 0.1364.0
issue: Refs #2789
ledger+: desktop app | the page pane is called Browser, as the console's is, in the Panes panel, its tab and the command box ("Show Browser"), and its page lives while a window holds the pane, drawn, a tab behind or resting in a session not shown, so it comes back as it was; the browser stops when the last such pane is closed (`shell::view::tests::places::the_panel_offers_the_browser_and_a_press_opens_it_with_its_bar`, `shell::view::tests::outside::a_browser_page_lives_on_while_its_pane_is_out_of_sight`, T0)
cut: desktop/crates/app/src/seen.rs | panes.any(|pane| grid.window_of(pane.id).is_some()) | a page engine runs while any window holds its pane, drawn or not, so a Browser behind a tab keeps its page
---
Yi Desktop's page pane was called "Web app", so nobody looking for a browser found it, and the console already calls the same pane Browser. It is Browser now, in the Panes panel, on its tab and in the command box. It is the same pane: an address field, back, forward and reload over a live page.

The page also survives being out of sight. Before, the page engine was stopped as soon as the pane went behind another tab or the person looked at another session; coming back showed the last picture of a page that no longer answered. The engine now runs while any window holds the pane and stops only when its last pane is closed. The same holds for the Report, IPython and Remote desktop pages.
