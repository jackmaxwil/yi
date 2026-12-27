---
issue: Refs #3253
cut: crates/runtime/src/skills/matching.rs | average_lengths: [f64; 4], | scoring a whole skill's text suggested something on 515 of 538 messages that needed nothing
cut: none crates/runtime/src/rules.rs
cut: none crates/cli/src/debug.rs
cut: none crates/runtime/tests/rules_e2e.rs
cut: none docs/YI_DESIGN.md
cut: none skills/yi/write-skill/SKILL.md
shares: #3252 its design lines are in other sections
shares: #3259 its design lines are in other sections
shares: #3247 its design lines are in other sections
shares: #3141 its design lines are in other sections
shares: #3219 it adds a test elsewhere in the same file
shares: #3250 it adds one field to the rule engine beside the one this replaces
raise: tests +84, comments +13
decision: One local matcher reads `trigger:` and `match_phrases:` for every `skills.routing` mode and for `yi debug skills`, and hears a phrase loosely: its words in order with at most two others between, most word endings ignored, one-letter typos forgiven; whole-text scoring and the built-in word lists for `debug`, `assess` and `land` are gone (amends D829) | the letter-for-letter rule pointed at a fitting skill for 70 of 344 real messages that called for one, and the new matcher for 150, with a wrong pointer on 38 instead of 11 of 538 that called for none | set `GAP` to 0 and drop `near` in `skills/matching.rs`
ledger~: local skill matching | preview | live
ledger~: local skill matching | rare-anchor token matching, grouped match phrases and fielded BM25F recall with bounded profiles and explicit rival exclusions | the phrases a skill carries, heard in order with up to two words between, endings and one-letter typos ignored, on the person's own words alone; an even match goes to the repository, then Yi's own, then other bundles, and a skill whose plugin is missing or whose file is walled is not pointed at
ledger~: skill routing diagnostics | explain local choices without injecting bodies | print what a session here would add behind a message, a loaded body cut to its first line
---
Yi points at a skill when a request is worded differently from the skill's phrase. "Create a technical implementation plan" now finds `plan`, "shipt it in pr" finds `land` and `ship`, and "migrate it" no longer finds `assess`. Phrases in `match_phrases:`, which only the `preview` and `auto` settings read, count in the default setting too.

A message the rewriter polished is matched on the words the person typed, not on the polish. `yi debug skills --match` runs the session's own code, so its answer is what a session without a read wall does.

A trigger that was part of a word stops matching: `postgres` no longer hears "postgresql", so write both.
