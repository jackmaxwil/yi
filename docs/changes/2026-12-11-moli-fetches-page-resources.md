---
version: 0.1432.0
issue: Refs #2481
raise: comments +1, crate browser +3, crate runtime +32, tests +33
cut: crates/runtime/src/browser_host.rs | let origin = yi_browser::Origin::page(html)?; | rewritten as a page served beside the 3x2 PNG's own origin, the only shape where the test can prove the engine fetches the picture
ledger+: console browser pane | the engine is started with `--resource`, so a page's images, fonts, audio and video are fetched and drawn instead of staying blank (`a_cell_drives_a_real_page_through_any_cdp_method`)
---
Moli fetches an optional resource family only when a flag asks for it, and `yi-browser` asked for none: a page opened from `yi.browser` or from the pane requested no image at all, yet `<img>` still fired `load` with `naturalWidth` 0, so every picture, web font and video on a page drew blank and nothing reported a failure. The launch now passes `--resource`, one family flag covering all four. A page's 240x90 PNG decodes at 240x90 through the default launch, where it decoded at 0x0 before, and the pane paints it.

`yi.browser`'s capture was never the fault: the PNG it wrote was correct, and a page whose picture was blank in the pane was blank in the capture too, since both come from the same engine.
