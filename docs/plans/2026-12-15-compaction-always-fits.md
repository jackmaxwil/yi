# Compaction that always fits: implementation plan

```
status: plan only, 2026-12-15. No code in this change.
scope:  yi-context (account, policy, cut, prepare, serialize, new fit module),
        yi-runtime (compaction, session/run, session/hooks, provider), yi-loop (none),
        docs (change file + ledger lines per landed PR).
```

## 1. Outcome

A session whose history exceeds the model's context window can always compact. The
compaction request always fits the summarizer's window. The replacement it leaves always fits
the loop model's window. The loop never sends a request whose charged size is over the
window, and the model's environment line always reports the live charge.

## 2. The invariant

**Statement.** For a target model M with window W and the output cap actually sent,
`output_cap(M) = min(M.max_tokens, OUTPUT_CEILING=32768)`:

1. Every request on the wire satisfies `charge(request) <= W - output_cap(M)`.
2. Whenever the next loop request would violate (1), `Compactor::maybe_compact` returns
   `Applied`, either `Summarized` or `Elided`, and the replacement R it returns satisfies
   `charge(next_loop_request(R)) <= W - output_cap(loop_model)`. This is what
   "it should always be able to compact" means.
3. `maybe_compact` returns `Err` only in two cases: `Unsaved` (the ledger refused the write;
   the existing rule is to never apply an unsaved compaction) or `OverheadTooLarge` (the fixed
   scaffold alone plus the minimum marker exceeds `W - output_cap`; the error names the four
   numbers and no provider call is made). It never fails because the history is too big.
4. A compaction that emits an elision does not count toward `MAX_FAILURES` and does not set
   the run's `gave_up` for fitting. `gave_up` suppresses further summarizer calls in that run
   only, and the hook still returns the fitting elision when one is needed.

**How the design enforces it (single choke point).** Every path that builds a model-facing
request or a stored replacement goes through the same two functions in yi-context:

- `charge(request) -> Tokens` is the only token arithmetic used by trigger, fitter, summary
  request, elision, replacement check and the environment gauge. It charges the actual parts
  of the request: system prompt, tool table when warm, converted messages, directive,
  previous summary, user key and request tail. It applies the calibrated factor from §4.1.
- `fit_request(parts, budget, rules) -> Fitted` subtracts the fixed scaffold, fits the
  reducible parts with `fit_window` (§4.3) and returns a request whose `charge` is `<= budget`
  by construction, with a post-condition check that returns `OverheadTooLarge` if the
  scaffold itself cannot fit.

The invariant is therefore not checked case by case at five call sites. It is a post-condition
of `fit_request`: the summary builder, the replacement builder, the elision builder and the
retry ladder all call it, and nothing else is allowed to call `provider.stream` for compaction
or `append_compaction` without the fitted result. The loop's own request is protected because
the compaction hook runs at every boundary before the request and returns `Some(replacement)`
whenever the charged next request would exceed the bound.

## 3. Bug fixes

Each bug from the investigation is fixed at its owning component. The listed test lands in
the same PR and is seen red against the unfixed code.

### B1. Retry trims by message count, not tokens

**Component:** `crates/runtime/src/compaction.rs` (`maybe_compact`), new
`crates/context/src/fit.rs`.

**What changes:** delete the `attempts = [(len / 4, false), (len / 2, false)]` /
`[(0, warm), (len / 4, false)]` index ladder. Build every attempt from
`fit_request(messages plus digest plus directive, budget, rules)`. The retry ladder varies the
budget factor (§4.8), not the message index. Each attempt is charged locally before it is
sent.

**Why this removes the failure:** an attempt's size is now a function of the token budget,
not of how many messages exist, so one huge recent tool output cannot survive every trim.
Every attempt is strictly smaller than the one before it, and the last attempt is the
fitted floor (§4.6), which fits by construction.

### B2. The summarizer is sent the whole conversation

**Component:** `crates/runtime/src/compaction.rs` (`maybe_compact`, request builder).

**What changes:** the summary request no longer sends `messages[skip..]`. It sends the
directive, the previous summary (capped), and the output of `fit_window(messages, message
budget, rules)` for the summarizer's window. `prepare_compaction`'s split keeps its role for
`retained_tail`, file ops and the view, but the summarizer input is the fitted window, not
the live full list. Older material the window did not reach is carried by the previous
summary and, when there is none, by the deterministic digest (§4.4).

**Why this removes the failure:** the request that was supposed to relieve an over-window
history is no longer the same size as the history. It is bounded by the summarizer's window
minus its scaffold and output cap.

### B3. Trigger and rescue use different rulers, leaving a dead zone

**Component:** `crates/context/src/account.rs` (charge), `crates/runtime/src/compaction.rs`
(`sent`, `due`, `elide`), `crates/runtime/src/session/run.rs` (request tail charge).

**What changes:** replace the three rulers (`estimate_context` chars/4,
`sent` bytes/3 trailing, provider usage) with one `charge` used by `should_compact_with`,
`sent`, the elision gate and the elision room formula. `LoopRequest` carries the request
tail (environment and MCP block) so the compactor charges the same complete request the loop
sends. The elision feature test is no longer `estimate_context(messages).tokens < window`.
It is "is the charged next request over `window - output_cap`?"

**Why this removes the failure:** the dead zone existed because the trigger could fire while
the rescue returned `None` by its own smaller estimate. With one function, `due` is true
exactly when the elision gate is true, and the tail is counted so the charge matches the
bytes the provider will see.

### B4. Elide drops zero messages and treats it as nothing to do

**Component:** `crates/runtime/src/compaction.rs` (`elide`), `crates/context/src/fit.rs`.

**What changes:** `elide` is rebuilt on `fit_window` and returns `None` only when the
charged next request already fits the window unchanged. It no longer returns `None` based on
`elision.messages == 0`. The elision record counts both dropped messages and messages whose
content was excerpted; truncating an oversized message is an elision with a marker and a
notice. Pinned items (the first typed message, the run opening prompt) have an excerpt
fallback instead of being kept whole unconditionally.

**Why this removes the failure:** in the post-compaction shape
`[CompactionSummary, User, ...]` the old code computed a dropped range of exactly the
pinned message and returned `None`. The new code treats a truncated or fully dropped tail as
an applied elision and always produces a replacement that fits.

### B5. Reserve is short by the output cap

**Component:** `crates/context/src/policy.rs` (`reserve_for`, `MAX_OUTPUT_HEADROOM`),
`crates/runtime/src/provider.rs` (`OUTPUT_CEILING`, `output_cap`).

**What changes:** define the output cap once, in yi-context (or yi-types, since both crates
depend on it) as `min(model.max_tokens, 32_768)`, and have `provider.rs` send that same
value. `reserve_for` becomes `max(reserve_tokens, output_cap(model) + threshold_below)`.
`MAX_OUTPUT_HEADROOM` stops capping the headroom below what the request actually sends.

**Why this removes the failure:** with a 32,768-token output the old 20,000 cap plus 13,000
threshold yielded 33,000, leaving 232 tokens of the intended 13,000-token gap for the
summary directive. At the threshold the loop request already had almost no headroom and any
summary request added the directive on top and went over. The reserve now matches the wire
request.

### B6. Large trailing tool result skips the first compaction

**Component:** `crates/context/src/cut.rs` (`select_cut`).

**What changes:** when the backward accumulation reaches `keep_recent_tokens` inside a block
of ToolResults, find the nearest cut point at or before `index` by searching backward, not
`first_cut` at the start of history. If there is none (the message is not a cut point), keep
going back until one is found or the start is reached.

**Why this removes the failure:** `first_cut` was usually index 0, which made
`first_kept_index = 0`, `messages_to_summarize` empty, and `prepare_compaction` return
`None` with no notice. A 20k-token tool output at the turn end now yields a split turn with a
valid kept tail instead of a silent `NotDue`.

### B7. The summarizer's own window is ignored

**Component:** `crates/runtime/src/compaction.rs` (`maybe_compact`, `elide`).

**What changes:** compute two budgets. The summary request budget uses
`summarizer.context_window` and `output_cap(summarizer)`. The replacement and next-request
budget uses the loop `model.context_window` and `output_cap(model)`. The warm/cold choice
still compares `summarizer == model`. `elide` fits the replacement against the loop model,
never the summarizer.

**Why this removes the failure:** a configured smaller summarizer used to be compared
against the primary's larger window and failed with 400 on every attempt. The two budgets
are now each checked against the model that will receive that request.

### B8. No fit check on the replacement, and the last-compaction guard

**Component:** `crates/runtime/src/compaction.rs` (`maybe_compact`, save path),
`crates/context/src/prepare.rs` (`prepare_compaction`).

**What changes:** before `append_compaction`, compose the replacement
(`CompactionSummary` plus retained tail plus file lists and view) and charge the next loop
request built from it (system, tools, tail, replacement). If over the model's budget,
shrink the retained tail with `fit_window` first, then shorten the summary head/tail with a
marker, until the post-condition holds. `keep_recent_tokens` remains a preference, never a
cap. `prepare_compaction` stops returning `None` merely because the last entry is a
`Compaction`; it returns a preparation with an empty summarize set, and `maybe_compact`
routes an over-budget projection through the fitter. It returns `None` only when the
projection already fits and nothing needs compacting.

**Why this removes the failure:** a successful summary with one huge recent message could
save a replacement that was still over the window, and the next boundary could not
re-compact because the last entry was a compaction. Both paths now end in the same
post-condition.

### B9. Cold serialization only truncates tool results

**Component:** `crates/context/src/serialize.rs` (`serialize_conversation`,
`push_assistant`, `tool_output`), `crates/context/src/fit.rs`.

**What changes:** every serialized part gets a per-kind cap: tool results keep the existing
2,000-char head, tool-call arguments get a head-and-tail cap with kept/total counts,
thinking blocks are capped or dropped for older turns, assistant text and user/custom text
are capped through the same excerpt function. The assembled text is then fitted to the
budget with a final head-and-tail excerpt marker. Only tool results were capped before.

**Why this removes the failure:** the cold retry used to be nearly as large as the warm
request while dropping all tools, because giant `write` arguments, reasoning blocks and
assistant text were serialized whole. The cold request is now bounded by the same budget.

### B10. Failed compaction still sends the over-window request

**Component:** `crates/runtime/src/compaction.rs` (`loop_hook`, failure path),
`crates/loop/src/run.rs` (contract unchanged; it continues to trust the hook's return).

**What changes:** when the summarizer ladder fails and the charged next request is over
budget, the hook returns the elision replacement instead of `Err` plus `None`. The `failed`
report and `failures` counter are reserved for failures that could not produce a fitting
replacement. `gave_up` still stops further summarizer calls within the run, but never stops
the deterministic fit. `/compact` and the suspended-breaker path use the same ladder. If the
scaffold alone cannot fit, the hook returns `Err(OverheadTooLarge)` and the loop refuses the
request instead of calling the provider.

**Why this removes the failure:** the old hook set `gave_up` after one failure and returned
`None`, so the loop immediately sent the unchanged history and got the provider 400 again.
With a fitting replacement always returned when over budget, the loop has nothing over the
window to send.

### B11. The model-facing gauge is stale or zero during a run

**Component:** `crates/runtime/src/session/hooks.rs` (`compact_status_handle`),
`crates/runtime/src/session/run.rs` (`run_once`), `crates/runtime/src/compaction.rs`
(`Compactor`).

**What changes:** add a live charge cell to `Compactor` (an atomic token count plus the
model it was charged on). Every `loop_hook` boundary call records the charge of the request
the loop is about to send, even when compaction is not due. `run_once` clears it when the
run ends. `CompactStatus` prefers the live charge while a run is active and falls back to
the stored messages estimate when idle, so the environment line and `compact.status` show
the real current request. `shared.messages` remains the resume snapshot.

**Why this removes the failure:** `compact_status_handle` read `shared.messages`, which
`run_once` only writes after the whole tool loop returns. A new session therefore showed
`0 of 1M` for its entire first run (reproduced live on this model), and a long run showed
the previous run's size while the context grew.

## 4. The truncation algorithm

### 4.1 One charge

`charge` lives in yi-context and is the only token arithmetic. It takes the parts of a
request as separate arguments so nothing is omitted: system prompt, tool table (only when
warm), converted messages, directive, previous summary, user key, and request tail. Each
message is charged from its largest serialized form so conversion cannot grow it. It keeps a
calibration factor `alpha` learned per session: after a reply with usage `u`, compare `u` to
the raw bytes/3 charge of the request that produced it and smooth `alpha` within a clamp
(default 1.0, floor 0.75, ceiling 3.0). `charge(request)` is `alpha * raw_bytes / 3` rounded
up. This closes the gap between the estimator and providers whose tokenizers count more
tokens per byte (code, JSON, CJK). All decisions use `charge`.

### 4.2 Budgets

A budget is always `window - output_cap(model) - margin`, and then the fixed scaffold is
subtracted by `fit_request`: system prompt, tools when warm, directive, user key and request
tail. The summary budget uses the summarizer's window and cap. The replacement and next-loop
budget uses the loop model's. Shares for the reducible parts are `FitRules` fields with
tested defaults: previous summary and file lists at most 25% of the remaining budget, pinned
prompts at most 20% together, deterministic digest at most 10%, the rest for the kept tail.
A share is a ceiling, not a reservation: unused share flows to the kept tail.

### 4.3 fit_window: what is truncated or dropped, in what order

`fit_window(messages, budget, rules)` is a pure function over the sequence. It never calls a
model and always returns a result that fits the budget.

The **order** is fixed, newest and highest-priority first:

1. **Drop internal noise first.** `drop_internal` removes wrapped per-request context and
   read notices that carry no dialogue, before any budget accounting.
2. **Keep the newest turns whole, walking backward.** At a cut point (not a ToolResult),
   keep a message if its charge fits the remaining budget. A tool call and its results are
   one block: never keep a call without its results or start the kept tail on a result.
3. **Excerpt the first message that does not fit.** Keep its head and tail within the
   remaining budget, splice the excerpt marker (§4.5), then stop keeping older messages.
4. **Fill remaining budget with the digest** of what was dropped, newest dropped groups
   first, one brief line each, capped by its share and by the remaining budget. Lines are the
   existing brief form (tool name, target, size, typed-message head).
5. **Insert the loud elision marker** where the drop begins, naming kept of total, the cap
   that cut it, the window that forced it and `read("history://self/since/0")`.

For a summary request the same walk runs over the live messages; the previous summary is
the first carried item (bounded by its share, excerpted if larger) because it is the only
lossless carrier of everything older. If there is no previous summary, the digest fills the
gap. The result is passed to the request builder and re-charged; if conversion grew it, the
budget is lowered by the excess and the walk runs again (bounded loop, always terminating
because the kept set shrinks).

### 4.4 What is safe to lose versus what must be preserved

Priority classes, highest preserved first:

- **Must preserve, always:** the fixed scaffold needed to ask anything (system prompt, tool
  names when warm, the directive prompt stripped of optional text if it is huge, the elision
  marker itself), the current run's opening prompt (the task being worked) and the newest
  typed user message, the previous summary's `## Values` and `## Dropped` rows via
  `keep_values`, file paths and view lines, and every address that lets the model read the
  loss back (`user://N`, `history://...`, file paths). A pinned prompt is preserved whole
  while it fits its share, excerpted when it does not, never silently dropped.
- **Safe to lose in full once the summary covers it:** old tool results, old assistant
  prose and reasoning, old tool-call arguments, old user messages beyond the retention floor
  (retained as excerpt or digest line plus address), the bodies of wrapped host contexts.
- **Partially reducible:** a single message larger than the remaining budget. It is never
  split into an invalid sequence: either it is a cut point and becomes an excerpt, or it is
  part of a tool block and its results are excerpted first, then the block is dropped whole
  if nothing remains. Its head and tail are kept (the beginning carries the request, the end
  carries the latest result), never just a middle slice.

### 4.5 Partial reduction: the excerpt grammar

`excerpt(message, limit)` reduces text at character boundaries with `floor_char_boundary` /
`ceil_char_boundary`, keeping half the limit from the head and half from the tail (or all
head when the limit is too small for two halves) and splicing:
`[… K of N chars kept (KEEP_CAP limit); the rest: read("history://self/since/0")]`.
The kept/total counts and the cap name are exact. Non-text blocks (images, unread content)
are replaced by a named one-line placeholder with the same pointer, not silently dropped.
An excerpted message keeps its role and any tool call id/name so tool pairs stay valid; its
arguments or content are what gets shortened. The same marker family is used in the
summarizer input, the replacement summary and the elided loop tail, so the model can tell
what it is reading everywhere.

### 4.6 Worst case: nothing left to drop

The floor is the fixed scaffold plus the smallest elision representation: a
`CompactionSummary` whose body is the marker line (and any previous summary text truncated
to the minimum meaningful prefix), plus, if any budget remains, a head excerpt of the
current opening prompt. Everything else is dropped and counted in the marker.

This floor is bounded. The directive prompt is capped before it enters the scaffold (the
instruction block is the only growing part; user `/compact` instructions are excerpted like
any text), and the marker itself has a fixed maximum length. Therefore:

- If `window - output_cap > charge(scaffold) + charge(floor)`, `fit_request` always
  produces a fitting request and a fitting replacement. That is the "always be able to
  compact" guarantee.
- If even the scaffold plus the one-line marker does not fit, the compaction cannot be sent
  to that model at all. `fit_request` returns `OverheadTooLarge` naming window, output cap,
  scaffold charge and the minimum marker charge. No provider call is made, and the error is
  shown rather than turned into a silent retry. This is a configuration/model mismatch (a
  window smaller than the system prompt), not a history-size failure.
- `fit_window` never returns an empty kept tail for a non-empty input unless the budget cannot
  even hold a marker; its last resort is the marker-only summary, which is a valid
  `CompactionSummary` and keeps the transcript recoverable.

### 4.7 Summary request, replacement, elision

- **Summary request:** `fit_request` with the summarizer's budget: system prompt, tools only
  when warm, the fitted conversation (newest whole messages plus excerpt of the waterline
  message plus digest plus the marker), and the directive (instructions, previous summary,
  user key). Warm is tried first when the summarizer equals the loop model and the fitted
  warm request fits; otherwise the cold serialized form is produced by `fit_request` too,
  with every part capped per B9.
- **Replacement:** after a successful summary, compose the summary text, the file lists and
  the view, then fit the replacement against the loop model's budget: kept tail newest-first
  with excerpts, summary shortened if needed. The stored `Entry::Compaction` is the fitted
  replacement, never a raw one.
- **Elision:** the same fitter with no model call. Previous summary preserved and bounded,
  opening and newest typed message excerpted to their share, newest kept tail, digest of the
  rest, notice in summary, marker where dropped, and the queued notice. It is applied
  whenever the charged next loop request would exceed the window, regardless of whether a
  summary was attempted.

### 4.8 The shrink ladder

The retry is on the budget factor, not on message indices. Start `f = 1.0`. Build with
`fit_request(..., budget = f * B)`, charge it, and while the charge is over the target,
lower `f` by `target / charge * 0.95` and rebuild locally without sending. On a provider
error, parse the numbers already in its text: `maximum context length is W tokens` and
`requested about R tokens (X of text input, T of tool input, O in the output)`. For a
context-length error set `f = f * (W - O) / (R - O) * 0.95`, rebuild, and retry. If a
context-length-looking error has no numbers, halve `f`. Cap the ladder at four provider
attempts and refuse to send a request whose charge is not strictly smaller than the previous
one. When the ladder reaches the floor and the provider still fails for a non-space reason,
fall through to the deterministic elision; when the ladder reaches the floor because space
is the only problem, the floor fits by construction and the provider accepts it.

## 5. Sequencing and landing order

Each stage is one PR with its tests, green `just check`, and (for the stages that change a
ledger-visible behavior) the change file and ledger lines required by the workflow. They
land in this order; a later stage depends on the earlier ones as shown.

### Stage 0: one charge and the real budget (B3 partial, B5)

**Depends on:** nothing. **Contents:** yi-context charge with calibration; move/define
`OUTPUT_CEILING`/`output_cap` so policy and provider agree; `reserve_for` uses the real
output cap; `LoopRequest` gains the request tail charge source; `sent`, `due` and the
environment status start charging the same request shape. **Why first:** every later budget
is computed from this; landing it alone already removes the dead zone's arithmetic and the
232-token reserve bug. Tests: reserve arithmetic for large and small `max_tokens`, charge
equality between trigger and next request, tail included.

### Stage 1: the fitter and the excerpt primitive (B2 partial, B4 partial, B9 base)

**Depends on:** Stage 0 (tokens and `charge`). **Contents:** new
`crates/context/src/fit.rs` with `fit_window`, `excerpt`, `FitRules` and the marker
grammar; per-kind caps in `serialize.rs`; char-boundary tests; property tests that the
post-condition holds and the result is monotone in budget. **Why here:** both the summary
request and the elision floor consume it.

### Stage 2: the summary path on the fitted input (B1, B2, B6, B7)

**Depends on:** Stage 1. **Contents:** `maybe_compact` builds requests with `fit_request`
on the summarizer's window; `select_cut` backward fallback; `prepare_compaction` no longer
returns `None` on a trailing compaction when the projection is over budget; the index
attempt ladder is gone. Tests: the screenshot-shaped 1.2x-window history summarizes with a
fitting request, a large trailing tool result compacts on the first boundary, a smaller
summarizer window is honored.

### Stage 3: retry ladder, verify-before-save (B1 retry half, B8)

**Depends on:** Stage 2 (the builder it retries). **Contents:** parse provider error
numbers into the budget factor; the strictly-smaller guard; replacement charge check and
shrink before `append_compaction`. Tests: the exact provider 400 string from the incident
yields a strictly smaller fitting second attempt, a successful summary whose kept tail is
over window is shrunk before storage, `prepare_compaction` re-compacts a still-over
projection.

### Stage 4: elision as the floor and loop failure semantics (B4, B10)

**Depends on:** Stage 1 for the fitter and Stage 3 for the verification path. **Contents:**
`elide` rebuilt on `fit_request`; zero-drop early return removed; elision counts excerpts;
`loop_hook` returns the fitting elision when the summary fails and the request is over
budget; `gave_up` only stops summarizer calls; failure counters exclude elisions; the
`OverheadTooLarge` refusal path. Tests: post-compaction shape elides and fits, worst-case
floor equals marker plus excerpt and fits, the loop has no over-window request after a
failed summary, breaker does not pause a session that elided successfully.

### Stage 5: live gauge and docs (B11)

**Depends on:** Stage 0 (the charge) and lands after Stage 4. **Contents:** live charge
cell on `Compactor`, boundary recording in `loop_hook`, clear in `run_once`, status prefers
it while a run is active; change file and ledger rows for the behavior changes; doc updates
for the invariant and the new module. Tests: environment block carries the live nonzero
charge during a tool loop and falls back to the stored estimate when idle.

## 6. Verification

All tests are run red against the unfixed code first (`just baseline` for the nextest
filter or the stage's branch before applying the fix), and the red failure is recorded in
the PR's Seen red section. The repository's `just check` is the gate by exit code; the
faux provider and the OpenRouter stand-in stay offline. T2 journeys use the real binary in
a temp HOME.

**Unit tests for the charge and budgets (Stage 0).**
- `reserve_for` with `max_tokens` 131,072 and 16,384 equals `output_cap + threshold_below`
  in both cases; the old 20,000 cap case is the regression.
- `due` and the elision gate return the same verdict for a history in the old dead zone
  (`usage` plus trailing chars where the chars/3 and chars/4 estimates straddle the window).
- The request tail is counted: a large environment block moves the charge and the trigger.

**Fitter tests (Stage 1).**
- Exact fit: a message list whose charge equals the budget is kept whole, no marker.
- One token over: the waterline message becomes an excerpt, the marker names kept of total
  and the cap, and the result re-charges at or under budget.
- A single message larger than the whole budget: the kept tail is that message's excerpt,
  not empty, with the read address.
- Unicode and char boundaries: excerpting CJK/emoji text at odd byte offsets never panics
  and reports character counts.
- Tool shape: a kept assistant tool call keeps its results; the kept tail never starts on a
  ToolResult; a block too large to fit has its results excerpted first and is dropped whole
  only when nothing fits.
- Pinned prompts: an opening prompt larger than its share is excerpted, not dropped; a
  second message is still kept when the remaining budget allows.
- Previous summary larger than its share: head-and-tail excerpt with the marker, Values
  rows kept as far as the share allows.
- Worst-case boundary: the budget is set to exactly the scaffold plus the one-line marker,
  then one token less. At the boundary the result fits; one token less returns
  `OverheadTooLarge` naming the four numbers and no panic or zero division. This is the
  truncation-at-its-limit case.
- Property test: random message sizes (including empty, multi-megabyte and mixed Unicode)
  always satisfy `charge(fit_window(m, B)) <= B` for every `B` above the floor, and the kept
  length is monotone in `B`.

**Summary path tests (Stage 2, off the OpenRouter stand-in).**
- The screenshot history (approximately 1.2 times the window, one recent oversized message)
  produces summarizer requests under the window on every attempt and a summary that
  applies; the old fixed-index attempts fail this.
- A summarizer with a smaller window than the primary receives requests under its own
  window while the replacement fits the primary's.
- A trailing block of ToolResults whose charge reaches `keep_recent_tokens` produces a
  summary on the first due boundary (the old `select_cut` returned NotDue).
- Every request on the stand-in is checked against `window - output_cap` by the test's own
  byte count, not by the code's estimator.

**Retry and replacement tests (Stage 3).**
- The provider's exact 400 text from the screenshot is fed back: the parser extracts the
  window, requested and output numbers, the next attempt is strictly smaller by charge and
  fits, and the summary applies.
- A context-length error with no numbers halves the budget; a non-context 500 does not
  shrink and goes straight to the elision path.
- A successful summary with retained tail plus summary over the loop window is shrunk
  before the ledger entry is written; the stored replacement's next request fits.
- A branch whose last entry is a `Compaction` but whose projection is still over window
  re-compacts instead of returning NotDue.
- Four attempts that stay over are never sent unchanged; the ladder observes strict
  decrease and stops at the floor.

**Elision and loop tests (Stage 4).**
- Post-compaction shape over window: `elide` applies with a nonzero marker and fits; the
  old `dropped == 0` return is the regression.
- Worst-case history with nothing left to drop: the replacement is the marker plus the
  excerpted opening prompt, fits, the transcript still holds every original entry.
- A summary failure while the next request would overflow returns an applied elision, the
  loop's next request fits the window, and the session does not set the paused breaker.
- `gave_up` suppresses a second summarizer call in the same run but not the elision.
- Scaffold larger than the window: the hook returns `OverheadTooLarge`, no provider stream
  is opened.

**Gauge test (Stage 5).**
- A faux session with several tool steps: the environment block on the second and later
  requests reports a positive current charge, not zero and not the previous run's count;
  after the run ends the idle status falls back to the stored message estimate.

**End-to-end.**
- A T2 real-binary run offline with the faux provider drives a tool loop past a small
  window and completes with a compaction applied and the environment charge changing.
- `just check` by exit code after every stage; size ceilings raised only as change-file
  `raise:` lines, and baseline ratchet commits kept separate.
