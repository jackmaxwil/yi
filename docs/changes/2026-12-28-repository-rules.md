---
version: 0.1657.0
decisions: D984, D985, D986, D987, D988
issue: Closes #3319
growth: +1132 A model has to read the rules, judge a command and read a diff, and each needs its prompt, its reply checked against the file and its caps said aloud. Weighed and deleted: the per-process state map, the word tables as the main reader, the print-versus-logging guess, the edit and gate notes read off the transcript, and the rule-engine entries. Reused: checkpoints for snapshots and undo, the goal check runner, the permission broker for questions and the timeline for history
raise: tests +783, comments +82, crate runtime +1071, crate tools +26, crate loop +18, crate types +9, crate tui +6, crate cli +2
decision: Yi follows the committed AGENTS.md and CLAUDE.md as the one source of rules, read by a model and quoted by line, with no second list, no confirmation and no switch | Word matching missed rules in other words or languages and invented blocks from code names; a second list would drift from the file the user already keeps | restore `extract_line` as the only reader and drop `harness/reading.rs`
decision: A root run ends only when its own changes pass the closed paths, every written rule and the repository's check, which Yi runs itself on the tree as it is | Done was taken on a transcript line, so a piped, echoed or stale check counted, and style rules were never read again | unset `LoopConfig::finish` in `wire_finish`
decision: A rule or a check is waived by the person alone, in every permission mode and with no timer, on the fourth refused finish or the second identical call | Any unrelated `ask_user` call unlocked a rule, and Yolo and Auto had no way to ask at all | return `Approval::Nobody` outside Ask mode
decision: `ask_user` recommends by an option's `recommended` reason, goes on with it after `ask.waitSecs`, 300 by default, and waits when no option has one | The first option was taken as the recommendation whatever it said, and a question with a good answer held the work forever | drop the timer in `ask_user::wire` and set `ask.waitSecs` to 0
decision: `ask_user` answers itself only where nobody can be reached, no longer in every mode but Ask | A person at the screen in Auto or Yolo was never shown the question | restore the mode test in `PermissionBroker::unattended`
ledger~: extension system + yard + native voice/method | a clear repo rule refuses the matching call, and done waits for the discovered gate (`harness::nested_instruction`, `harness::clear_skip`, `harness::repo_gate_stop`) | a model reads the committed file and a call its lines forbid is refused with the line, then asked about; a root run ends only once its changes hold to every written rule and Yi's own run of the repository's check passes (`harness::nested_instruction`, `harness::a_closed_path_is_refused_then_asked_about`, `harness::yi_runs_the_check_itself_on_the_tree_as_it_is`, `harness::finished_changes_are_read_against_every_written_rule`)
shares: #3284 both change harness.rs, harness tests, YI_DESIGN.md, ledger-journeys.txt and the harness skill; this branch holds Yi to the committed rules, #3284 ships the start pack
cut: crates/cli/tests/cli_surfaces.rs | fn an_unattended_run_answers_ask_user_with_the_default_and_goes_on() -> TestResult { | the unattended run now goes on with the recommended option
cut: crates/runtime/src/ask_user.rs | if let Some(default) = input.get("default").and_then(Value::as_str) { | recommendation is an option's `recommended` reason, not a default label
cut: crates/runtime/src/harness.rs | use yi_permission::PathGlob; | word matching and the process-wide state map leave; a model reads the committed file
cut: crates/runtime/src/tools.rs | crate::harness::compile(&self.cwd, rules); | rules are read on the first change or command, not compiled from word tables
cut: crates/runtime/src/wiring.rs | crate::harness::compile(&wiring.cwd, engine); | the harness is wired as one object with a finish hook, not a compiled word table
cut: crates/runtime/tests/ask_user.rs | fn a_root_nobody_attends_is_handed_the_default_and_goes_on() -> TestResult { | the unattended root now goes on with a recommendation alone
cut: crates/runtime/tests/harness.rs | fn clear_skip() -> TestResult { | a forbidden call is refused with the line, then asked about
cut: crates/types/tests/settings.rs | AdvisorConfig, BashConfig, BrowserConfig, CatalogConfig, CheckConfig, ClassifierConfig, | AskConfig joins the settings imports
---

**Yi holds itself to the repository's own rules.** The committed `AGENTS.md` and `CLAUDE.md` are the
only source. A model reads them, so a rule in any wording or language counts, and a call a line
forbids is refused with that line quoted. The same call again asks you, in every permission mode.

Before a run ends, Yi compares what changed. A protected file changed by any hand is traced to the
call or commit that did it, and you keep it or undo it. The changes are read against every written
rule, and a finding must quote both the rule and the changed line. Then Yi runs the repository's
check itself, on the files as they are. After three refused finishes it asks you. With nobody to
ask, it reports the work as not done, and why.

**A question no longer holds the work forever.** When Yi recommends an option it says why, and goes
on with it after five minutes without an answer (`ask.waitSecs`; 0 always waits). A question with no
recommendation waits. Being listed first is no longer a recommendation.
