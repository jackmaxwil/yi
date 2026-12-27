---
version: 0.1557.0
issue: Closes #3124
shares: #3116 both add one constant block in desktop/crates/core/src/wire/request.rs beside its neighbours
growth: +228 the improve control's live length and saved default across runtime, ACP, console, TUI and desktop, plus the config-options move out of acp/lib.rs; weighed for deletion the desktop pane's per-pane pick state (replaced by thread state) and the client-side rewriter reset path
cut: crates/acp/src/lib.rs | fn config_options(session: &AgentSession) -> Vec<acp::SessionConfigOption> { | moved config_options and its helpers to acp/update.rs to keep lib.rs under its 1000-line ceiling
cut: crates/runtime/src/rewrite.rs |     start: RewriteLength, | replaced the fixed start with a lock-guarded current length that a pick moves on the live session
cut: desktop/crates/panes/src/chat/composer/rewrite.rs |     picked: Option<Option<RewriteLength>>, | the picked length moved from the pane's Control onto the thread so a rebuilt pane keeps it
raise: comments +2, crate acp +36, crate cli +1, crate console +106, crate runtime +33, crate tui +49, crate types +3, tests +164
ledger~: TUI | with `models.rewriter` named, Enter restates the draft at the composer's `improve:` length, shows it over the typed words, and sends on a second Enter; Esc restores the typed words | with `models.rewriter` named, Enter restates the draft at the composer's `improve:` length (short up to about 80 words, medium two to four short paragraphs up to about 180, long up to about 450), shows it over the typed words, and sends on a second Enter; Esc restores the typed words; a pick of a length applies to the open session and saves the default
---
The `improve` rewrite asks for a longer result at every level: short writes the request out as one complete instruction up to about 80 words (at most five times the draft, typo-only rewrites gone), medium gives two to four short paragraphs up to about 180 words (was one short paragraph), and long allows up to about 450 words (was 250). Short stays shorter than medium and medium shorter than long. Measured against the previous prompt on two drafts with the configured rewriter model, mean rewritten words went from 7.5 to 22 (short), 29 to 71.5 (medium), and 134.5 to 284 (long).

The improve length is sticky: picking a length in the composer updates the live session's rewriter, saves `rewrite.length` as the config default, and `_yi/config` reports the live length; the console keeps a growing pick across unrelated config frames and new panes, and desktop keeps the pick on the thread so a rebuilt pane keeps it. The config-options builder moved from acp/lib.rs to acp/update.rs to stay under the file ceiling; `schemas.lock` gained the `_yi/rewrite_length` params shape.
