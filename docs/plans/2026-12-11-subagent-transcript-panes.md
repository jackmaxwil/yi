# Subagent transcript panes: an implementation plan

Status: plan, for the owner's go-ahead. Nothing here is built.

The flow was chosen by the owner on 2026-12-11, verbatim: "- A, open besides.", after the
round that offered three flows. The performance half comes from a HAR pass in the same
session, restated in section 9 with the numbers it measured. The plan was reviewed
adversarially by a subagent on `openrouter/moonshotai/kimi-k3.1-pro`; section 13 lists what
that changed. This revision folds every one of those findings into the plan itself, so no
correction is appended as an afterthought.

Scope: the terminal app that `yi tui` launches (the multi-pane console) and the Desktop app.
The single-view app (`--solo`) gets the click and keeps its in-place swap, because it has no
panes at all (section 6).

## 1. What is built

1. The name in the agents table is the target. A press on a row opens that subagent's
   transcript as a pane beside its parent's, in the same window.
2. A second press never duplicates: a pane already showing that subagent comes forward.
3. The pane is the subagent whole: what it was asked, its calls, its results, its answer.
   Where a subagent has children of its own, the Desktop draws their table inside that pane.
   The terminal does not, and cannot yet: nothing on the wire says which subagent spawned
   which, so the terminal keeps one level of nesting in this plan (section 6).
4. Back is one click (a back link) or one key, and back never closes the pane.
5. A pane the user pressed stays after the subagent ends, and its header says how it ended.
6. Keyboard equals mouse.
7. Nothing opens by itself.

## 2. The shape

The feature is a composition of what already exists. No new noun, no dependency, no new
process, no kernel involvement.

| Capability asked for | Composed from | Status |
|---|---|---|
| A pane holding one subagent's transcript | Desktop: a chat pane whose thing is that child. Terminal: a console pane of its own kind, bound to that child | ✓ desktop, ✚ terminal |
| A press a person makes | Desktop: the row's own press handler. Terminal: a hit region per row, fed to the press walk both apps already run | ✓ desktop, ✚ terminal |
| Never two of the same | The rule that a thing already shown is reused | ✓ desktop, ✚ terminal |
| Back to the parent | The back link in the pane header | ✓ desktop, ✚ terminal |
| Readable after it ends | The host keeps a subagent's transcript after it ends and replays it on request | ✓ |
| Nothing opens by itself | The owner's rule that the app adds quiet tabs and never moves focus | ✓ |

## 3. What exists, and where

✓ **The Desktop opens this pane today.** `agents.open-chat`
(`desktop/crates/panes/src/chat/pane/child.rs:29`) dispatches a chat pane about the child's
address and focuses it (`child.rs:105`). The table's row carries the press and its own label
(`desktop/crates/panes/src/chat/pane/agents.rs:350`). The pane's header holds the back link,
Stop and the state (`child.rs:220`), its foot answers a question the child asks
(`child.rs:329`), and its `spawned` table makes a child's own children free (`child.rs:147`).

✓ **A console chat pane is a solo app.** `Chat` holds `yi_tui::app::App` and a `RemotePort`
(`crates/console/src/model.rs:180`), and it draws through the solo renderer
(`crates/console/src/render.rs:751`). `App::replay_entries` is public and appends a branch
into that app (`crates/tui/src/port.rs:562`).

✓ **A subagent's branch can be fetched and replayed.** `Command::ChildHistory` asks the link
(`crates/tui/src/app/bridge.rs:236`, `crates/console/src/app/chat.rs:789-795`) and the host
answers from its live transcript, its kept transcript, or the child's trail file
(`crates/runtime/src/fetch/transcripts.rs:39-47`). The console already receives those replies
per pane (`crates/console/src/app/chat.rs:386-397`).

✓ **The table renders in both terminals**, because both draw it through one renderer
(`crates/tui/src/roster.rs`, drawn from `crates/tui/src/render.rs:233-248`).

✓ **The solo app focuses a child in place today.** `focus::set_focus` commits a
`subagent <name> (n of m)` rule and replays the branch (`crates/tui/src/focus.rs:40`). Agent
mode picks a row, opens it on Enter, and binds a reply for a child that asks
(`crates/tui/src/pick.rs`, `crates/tui/src/app/asks.rs:112`).

✓ **A console can be driven headless**, with scripted keys and frame dumps
(`crates/console/src/lib.rs:689`, `crates/console/tests/drive.rs`), so every terminal gate in
this plan is a test rather than a claim.

✓ **What is capped, exactly.** A chat pane keeps every cell it has replayed: `History` holds
them all and the pane never trims (`crates/tui/src/render.rs:731-734`). `KEPT_CELLS = 50` is
the notebook's cap (`crates/console/src/model.rs:204`, `crates/console/src/app/notebook.rs:65`),
and `ANSWER_CAP = 1024` caps the roster's answer preview, not a transcript
(`crates/tui/src/roster.rs:34`). On the Desktop a transcript is capped at 100,000 messages and
1,024 child agents, and a frame at 32 MiB (`desktop/docs/architecture.md:107`).

A terminal child pane therefore has **no transcript cap today**. That is why section 4's byte
fuse is work, not a restatement.

## 4. What is new

1. ✚ **A console pane of its own kind for a child.** Not a session pane with an extra field.
   A session's events are copied to every pane bound to that session
   (`crates/console/src/app/chat.rs:195-211`), and the pane's port is the outbound side and is
   never on that path, so filtering has to happen where events are delivered. The new shape is
   `PaneContent::Child { session, child, chat }`, so `fan_out` and the reduction
   (`UiEvent::Child`, `chat.rs:212-215`) route by child id, and the parent-only updates at
   `chat.rs:353-426` (goal, plan, todos, claims, configuration) skip it.
2. ✚ **One wiring seam.** `ChildPane::open(win, pane, child)` beside `open_session_action`:
   focus a pane already bound to that child, else make one in the work place, and issue one
   `Command::ChildHistory` for it. The pane binds its app with
   `App::bind_child(&mut self, id, name, of, total)`, which is `set_focus` without the parent's
   committed rule.
3. ✚ **A press target per table row, in both terminals.** `ChatHits.children: Vec<(Rect, ChildId)>`
   in `crates/tui/src/hits.rs` and `Hit::Child(PaneId, ChildId)` in `crates/console/src/hit.rs:9`,
   both built from rects the table already lays out, both pressed through the walk that already
   exists.
4. ✚ **A bounded pane.** The reply is kept whole in the pane's own state, no larger than
   `8 MiB`; past that, the oldest entries are dropped and the pane's first row says so with a
   `[…]` row naming what was kept of what came, the fuse, and where the rest still lives. Only
   the rows are capped for the first paint (the last 200 cells), with the same kind of row
   naming the key that renders the rest from memory (rule 045). The wire does not change:
   `_yi/child_replay` carries `sessionId` and `childId` and the host answers with the branch.
5. ✚ **A row cache per chat pane**, keyed by `(width, revision)`, the pattern the console
   already uses (`Drawn<K, V>`, `crates/console/src/model.rs:236`), the revision bumped by
   anything that appends to that pane.
6. ✚ **Two Desktop facts**: whether the app holds a child's whole transcript, and a cached
   message list per pane keyed by that fact (section 7, S5).

## 5. Laws that bind the build

- Nothing opens by itself. A pane exists because a person pressed its row.
- Every cut speaks: a kept-of-total row naming the cap and the call that gets the rest
  (`045-loud-caps.md`).
- The pane is a view. The session stays the ledger; a pane rebuilds from the record.
- One surface, one target: the name opens, Stop stops, the answer field answers.
- Plain words on screen: a tab carries the task's name and a state word, never an id.
- No new dependency, no new process, no network on the paint path.
- Every stage ships its before and after: a scene run at `--label base` before the change, the
  same scene after, and the cell diff read (`085-tui.md`).

## 6. Decisions taken in this plan

| Question | Decision | Why |
|---|---|---|
| Does `--solo` get a split pane? | No. It gets the click and keeps the in-place swap | It has no pane concept; the pane lives where panes are, and `yi tui` launches the console |
| Does a pressed pane close when the subagent ends? | No, it stays to read | The owner's rule: a rule's tab closes with its thing, a pressed one never does |
| Where does a terminal child pane live? | With its parent's session, in the work place | It is about something in that session |
| What is the tab called? | The subagent's task name, plus its state word while it runs | The table's own words, so the bar reads like the rows |
| Can two panes show one subagent? | No | The existing "already shown is reused" rule, and the cheapest cap on work |
| Nesting in a terminal pane? | One level. A subagent's own children's table is Desktop-only until the wire names a parent | The child update carries no parent (`crates/types/src/subagent.rs:116-147`), and the Desktop attributes a child only from the stream that reported it |
| Answering from a terminal child pane? | Not in this change | Agent mode's reply binding already answers a subagent (`crates/tui/src/app/asks.rs:112`) |
| A subagent whose transcript is gone? | The pane says so, in the Desktop's words | Never a blank pane |

## 7. Stages

Each stage is a demo, a gate, and its own commit. Stages 0 to 4 are the terminal, 5 is the
Desktop, 6 is what happens at the end, 7 is the records. Each gate runs against the unfixed
code first and that failure is quoted in the pull request's `Seen red` section, one line a
test, with the fixture's provenance (`080-testing.md`).

### S0. Fixtures and scenes

- A generated subagent transcript for the large case. The file-size gate refuses anything over
  512 KB (`scripts/guardrails/check_blob_size.py:2`), so the large fixture is built at test
  time from a small committed recipe and generator, never committed whole. The recording it
  was modelled on was made with `evals/record.py --scrub-only` and stays out of the tree.
- A small family fixture (four subagents, the shape in the owner's screenshot) and a fifty
  case, under the same rule.
- The census script, `scripts/subagent_sizes.py`, committed so any branch can re-run it on a
  different store: `python3 scripts/subagent_sizes.py`, `--json` for a machine.
- Scenes under `scripts/proof/tui_see/`: `child-pane.drive` (console, four subagents, one
  press) and `child-pane-big.drive` (the generated large one).
- Demo: both scenes run on today's binary and dump frames showing the table.
- Gate: `just tui-see run child-pane --label base` exits 0 and its frames are kept. Every later
  terminal stage diffs against that run.

### S1. The console opens a child pane, by key

- `PaneContent::Child`, `Chat::child`, `App::bind_child`, the `fan_out` and reduction routing,
  and one `ChildHistory` per pane.
- The key: Enter on the picked row of a chat pane opens the subagent beside it.
- The pane's header: back link, state word, Stop.
- Demo: the key pressed in `child-pane.drive` draws the subagent's turns to the right.
- Gate, all in `cargo nextest run -p yi-console`: a drive test that presses and asserts the
  subagent's rule line and its first answer in the new pane; a test that a second open focuses
  instead of duplicating; a test that a repeated history reply replaces the pane's projection
  rather than appending a second copy (it appends today, `crates/tui/src/port.rs:562`); a test
  that a child pane draws no plan row and no goal.
- Seen red: those four, each against the unfixed code.

### S2. The console click

- The rects per row, the console's `Hit::Child`, the hover tint, the pointer, the label
  `Open <name>'s chat`, and a press that calls the same `ChildPane::open`.
- Demo: the drive clicks the row's rect.
- Gate: a drive test that clicks by rect and asserts the pane, and a test that a press on the
  answer field or on Stop still does its own thing.

### S3. A bounded pane and a cheap frame

- The pane's byte fuse and its two boundary rows, the 200-cell first paint, and the row cache
  in both terminals' chat panes.
- **The instrumentation this stage owes before it can claim a number**: a per-press timing line
  the drive writes (when the key landed, when the first frame carrying that pane's rows was
  drawn) into the existing paint report (`crates/tui/src/metrics.rs:9-18`), plus a
  release-profile drive command, since `just tui-see` builds the debug binary
  (`justfile:278-282`).
- Demo: `child-pane-big.drive` opens the large subagent, shows both boundary rows, renders the
  rest on the key, and prints the timing line.
- Gate: a test that a redraw with nothing changed builds zero rows; the byte fuse tested at the
  limit and one byte past it; the release-profile timing against section 9's targets, quoted in
  the pull request.

### S4. The solo app's click

- `ChatHits.children`, the same rects, pressed in `crates/tui/src/app.rs`, opening with
  `focus::set_focus` as Enter does today.
- **Mouse capture must widen.** The loop enables it only when `app.bottom_open() ||
  app.has_actions()`, and `has_actions` covers session and offer actions alone
  (`crates/tui/src/app.rs:923-925`, `crates/tui/src/app/pane.rs:98-104`), so a child hit joins it.
- A solo scene, `scripts/proof/tui_see/child-click-solo.drive`, run at `--label base` first.
- Demo: the solo drive clicks a row and the transcript swaps into that subagent.
- Gate: `cargo nextest run -p yi-tui` with a test that the click focuses and the back-to-parent
  rule follows, and one that capture turns on for a child row; the base and head diff read in
  the pull request.

### S5. The Desktop, three fixes

- **A freshness fact first.** `Transcript` carries messages, tools, wait, ended, unread,
  dropped, spend, compactions, stored ids and streamed bytes, and no revision or "the whole
  branch is here" flag (`desktop/crates/core/src/reduce/turns.rs:30-49`). The other two fixes
  cannot be judged without it, so it lands first and states exactly when it is set.
- No replay for a subagent the app holds whole, one for a subagent it does not.
- A cached message list per pane keyed by that fact, and rows capped past the same byte budget
  with the same boundary row.
- **Two existing tests change on purpose**:
  `desktop/crates/app/src/shell/view/tests/children.rs:113-117` and `:133-136` pin exactly one
  replay on first open and on restart. They are rewritten with the new rule and the pull
  request says why.
- Demo: the Desktop scenes `chat/agents-one|five|fifty` and the four-child recording, at base
  and at head.
- Gate: `just check` inside `desktop/`, the frame statistics from `YI_TRACE` for both runs, and
  the owner looking at the head pictures.

### S6. Ending, reaping, and the tab

- A pressed pane survives its subagent's end and says how it ended.
- A subagent reaped from the roster keeps its pane, and the pane says it is gone.
- Switching the session swaps the panes with it, as every other pane already does.
- Gate: a test per case in `yi-console` and `yi-tui`, and a Desktop scene for the ended case,
  base and head.

### S7. Records

- One change file per pull request, with `cut:` lines for anything removed, `ledger~` for the
  changed feature rows, and the issue cited.
- A journey line in `docs/ledger-journeys.txt` for each new drive test.

## 8. Not building

- Peek-then-open (option B), per-subagent automatic panes, a family tree pane, a window per
  subagent, a composer in the terminal's child pane, and any change to how subagents are
  spawned, streamed or recorded.
- Nesting past one level in the terminal. The condition to revisit is a parent on the child
  update; until then the table is the map.

## 9. Performance: targets and how they are measured

The inputs, from a census of one store taken in the session that produced this plan
(`scripts/subagent_sizes.py`: 6,802 session files, 169 subagent transcripts): a subagent
transcript is 151 KiB at the median, 1.6 MiB at p90, 3.8 MiB at p99 and 10.3 MiB at worst,
with a median of 18 entries and a largest entry of 52 KiB at the median (96 KiB at p90). The
frame ceiling is 8.3 ms, and the scheduler backs off to twice
the last frame's cost, capped at 200 ms (`crates/tui/src/frame.rs:4-7`), so one slow frame
lowers the screen's rate until it recovers.

| Target | Number | Measured by |
|---|---|---|
| Press to first painted row, median subagent | ≤ 16 ms | the timing line S3 adds, release profile |
| Press to first painted row, the large fixture | ≤ 120 ms | the same |
| Rows built on a frame where nothing changed | 0 | the frame counter S3 adds |
| Child-history requests per subagent per session | 1 | a counter on the pane's link |
| Panes that rebuild when one changes | 1, the front one | the frame counter, two panes open |
| Table formatting when the roster is unchanged | 0 | the frame counter |

The first two are targets, not measurements: nothing in the code prints a press-to-first-row
time today, which is why S3 builds the line before either can be claimed. If the large case
cannot be held, the row cap lowers and its boundary row says what was kept.

The three drains behind these numbers, worst first, and what answers each:

1. **The first paint of a large subagent.** Parsing, layout, wrapping and highlighting a
   multi-megabyte transcript inside one frame. Answered by the byte fuse, the 200-cell first
   paint, and a prepared projection instead of work inside the draw.
2. **Rows rebuilt per frame, per open pane.** The terminal rebuilds its live rows every frame
   and reformats the table's columns for every child; the Desktop rebuilds its element tree for
   every pane. Answered by the row caches, keyed by width and revision.
3. **Work for panes that are not in front.** Every subagent's events arrive whether or not
   anyone looks. Answered by routing per child, keeping one state per child, and letting a pane
   that is not in front mark itself stale.

Nothing here needs a dependency, a process or a kernel call, and no lock is taken on a draw
path: a pane draws from what the UI thread already holds.

## 10. Risks and rollback

- **Every console child pane holds a full solo app.** Memory follows the number of panes the
  owner opened, and the tab bar has no overflow past a handful of tabs. If that hurts before the
  overflow exists, the pane keeps its cells only while it is in front.
- **Parent-only chrome leaking into a child pane** (goal, plan row, todos). The guard is the
  routing, not the pane's port, and S1 tests it.
- **A subagent the host no longer holds.** The pane says so. On the census most sessions keep
  no child trail file, so the live case is the one to get right and the kept case the one to
  test.
- **Rollback**: each stage is its own commit, each pull request reverts alone, and the Desktop
  fixes stand without the terminal.

## 11. Landing

| Pull request | What | Issue | Change file |
|---|---|---|---|
| 1 | Terminal: S0 to S4, and S6's terminal cases | to file, `Closes #N` | `docs/changes/2026-12-11-terminal-child-panes.md` |
| 2 | Desktop: S5, and S6's ended scene | to file, `Closes #N` | `docs/changes/2026-12-11-desktop-child-panes.md` |

Pull request 1 owns `crates/tui`, `crates/console`, the fixtures and the scenes. Pull request 2
owns `desktop/`. They share no file, so they are not stacked. Gates: `just check` for each, the
scenes for each surface, and the Desktop's own `just check` for its part. Nothing is committed
before the owner says so.

## 12. Open questions

None blocking. Two the owner can overrule:

- The tab's title while a subagent runs: task name plus state word (proposed), or the name alone.
- The boundary row's key: one key that renders the whole rest (proposed), or a page at a time.

## 13. The adversarial review, and what it changed

A subagent on `openrouter/moonshotai/kimi-k3.1-pro` read this plan and the repository against
it on 2026-12-11 and returned thirteen findings. Each was checked against the line it cites
before it changed anything. All thirteen changed something, and one argument inside them was
wrong.

| Finding | What this plan now says |
|---|---|
| A stage was owed by no pull request | Section 11 assigns every stage |
| The event filter was proposed on the pane's port, where inbound events never pass | The pane has its own kind, and routing moves to `fan_out` and the reduction (section 4) |
| The terminal cannot draw a subagent's own children: the wire names no parent | One level in the terminal, and the condition to revisit is named (section 8) |
| The boundary row named no retained source | Entries are kept under a fuse, rows are capped (section 4) |
| A repeated history reply would append a second copy | S1's gate tests it |
| The Desktop has no freshness fact, and two tests pin today's replay | S5 lands the fact first and names the tests it rewrites |
| A 3 MiB fixture breaks the 512 KB file gate | The large case is generated at test time (S0) |
| A child row cannot be clicked while mouse capture is off | S4 widens the capture rule |
| The performance gate had no timing artifact and the scene runner builds debug | S3 builds the line and the release-profile run |
| The quoted caps were wrong: a chat pane keeps every cell | Section 3 states what is really capped |
| The review process wanted a base and head for each surface | Every stage names its base run and its diff |
| Seen red was asked for once, not stage by stage | Section 7 states it per test, per stage |
| The size census had no committed artifact | S0 commits the script that reproduces it |

The argument it got wrong: it read a testing rule as banning a recording of the owner's own
session. The same rule prescribes that recording, scrubbed, as the input shape, and bans only a
document being used as its own reference.
