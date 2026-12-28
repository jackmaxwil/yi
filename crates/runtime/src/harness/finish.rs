//! What stands between a run and its end: the changes since the last settled finish are held to the
//! closed paths, to every written rule and to the repository's check, each on the tree as it is.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use serde_json::Value;
use yi_tools::{CancelFlag, Checkpoints, TreeId};

use super::judge::{Guide, Verdict};
use super::{Approval, Harness};

/// Finishes refused before the user is asked, the cap the spec gate and `yi ask --check` use.
const REFUSAL_CAP: u8 = crate::spec::gate::REFUSAL_CAP;
const FINDINGS: usize = 10;
const ASK_CHARS: usize = 1_200;

/// The work not yet settled. It outlives a run that was cancelled, so its changes are still owed.
#[derive(Default)]
pub(super) struct Stretch {
    base: Option<Base>,
    writes: u64,
    /// The tree the check last passed on, and the one the rules were last read against.
    green: Option<Mark>,
    ruled: Option<(Mark, Verdict)>,
    refusals: u8,
    told: bool,
    last_word: bool,
}

#[derive(Clone)]
struct Base {
    at: Mark,
    since: u64,
}

/// The files as they were: a snapshot, or with no git to take one, how many calls had written.
#[derive(Clone, PartialEq, Eq)]
enum Mark {
    Tree(String),
    Writes(u64),
}

pub(super) struct Work {
    now: Mark,
    pub(super) trees: Option<(Checkpoints, TreeId, TreeId)>,
    /// The files this work changed, under the session's folder.
    paths: Vec<PathBuf>,
}

impl Harness {
    /// A run starts on `tree`; work a cancelled run left unsettled keeps its own start.
    pub fn started(&self, tree: Option<String>) {
        let mut state = self.state();
        state.readings.retain(|_, (_, reading)| reading.read);
        let at = tree.map_or(Mark::Writes(state.finish.writes), Mark::Tree);
        let since = yi_session::now_ms() / 1000;
        state.finish.base.get_or_insert(Base { at, since });
    }

    pub(crate) fn wrote(&self) {
        let mut state = self.state();
        state.finish.writes = state.finish.writes.saturating_add(1);
    }

    /// The model ran the check itself, alone and to exit 0: the same tree is not checked twice.
    pub(crate) fn passed(&self, command: &str) {
        let gate = self.state().gate.clone();
        if gate.is_some_and(|(gate, _, _)| gate == command.trim()) {
            let (now, _) = self.mark();
            self.state().finish.green = Some(now);
        }
    }

    fn mark(&self) -> (Mark, Option<(Checkpoints, TreeId)>) {
        let taken = (self.wired.get())
            .and_then(|wired| {
                let root = crate::checkpoint::checkpoint_root(&wired.home);
                Checkpoints::open(&root, &self.cwd).ok()
            })
            .and_then(|store| store.capture().ok().map(|tree| (store, tree)));
        let mark = match &taken {
            Some((_, tree)) => Mark::Tree(tree.as_str().to_owned()),
            None => Mark::Writes(self.state().finish.writes),
        };
        (mark, taken)
    }

    fn work(&self) -> Option<Work> {
        let base = self.state().finish.base.clone()?;
        let (now, taken) = self.mark();
        if now == base.at {
            return None;
        }
        let (Mark::Tree(from), Some((store, to))) = (&base.at, taken) else {
            let moved = |mark: &Mark| matches!(mark, Mark::Writes(_));
            return (moved(&base.at) && moved(&now)).then_some(Work {
                now,
                trees: None,
                paths: Vec::new(),
            });
        };
        let from = TreeId::new(from.clone());
        let changed = store.moved(&from, &to).ok()?;
        let paths = self.own(changed, base.since);
        (!paths.is_empty()).then_some(Work {
            now,
            trees: Some((store, from, to)),
            paths,
        })
    }

    /// A pull or a checkout brings in commits older than the work, and those are not its changes.
    fn own(&self, changed: Vec<PathBuf>, since: u64) -> Vec<PathBuf> {
        let since = format!("--since=@{since}");
        let asks: [&[&str]; 3] = [
            &["diff", "--name-only", "--relative", "-z", "HEAD"],
            &["ls-files", "--others", "--exclude-standard", "-z"],
            &[
                "log",
                &since,
                "--name-only",
                "--relative",
                "--format=",
                "-z",
            ],
        ];
        let named: Result<Vec<String>, _> = (asks.iter())
            .map(|ask| crate::lane::git(&self.cwd, ask))
            .collect();
        let Ok(named) = named else {
            return changed;
        };
        let named: HashSet<&str> = (named.iter())
            .flat_map(|out| out.split(['\0', '\n']))
            .collect();
        (changed.into_iter())
            .filter(|path| named.contains(path.to_string_lossy().as_ref()))
            .collect()
    }

    /// Why the run may not end yet, or none. Blocking: it runs the check and may wait on the user.
    pub fn finish(&self, stop: &CancelFlag) -> Option<String> {
        // Work first: a run that only looked costs no reading and no check.
        let Some(work) = self.work() else {
            self.settle();
            return None;
        };
        let by_file = super::check_by_file(&self.cwd);
        let readings = self.readings(super::instruction_files(&self.cwd));
        self.found_gate(match readings.iter().all(|reading| reading.read) {
            true => super::reading::check_of(&readings).or(by_file),
            false => super::discover_gate(&self.cwd),
        });
        let mut problems = self.closed(&work);
        let verdict = self.ruled(&work);
        let unread = verdict.unread;
        problems.extend(verdict.findings);
        if stop() {
            return None;
        }
        problems.extend(self.checked(stop));
        if stop() {
            return None;
        }
        if problems.is_empty() {
            return self.report_unread(unread);
        }
        self.refuse(&problems)
    }

    fn settle(&self) {
        let mut state = self.state();
        let writes = state.finish.writes;
        let green = state.finish.green.take();
        state.finish = Stretch {
            writes,
            green,
            ..Stretch::default()
        };
        state.allowed.clear();
        state.denied.clear();
        state.unjudged.clear();
    }

    /// Files a rule closes that changed all the same, by whatever hand: each needs the user's yes.
    fn closed(&self, work: &Work) -> Vec<String> {
        let mut held: Vec<(String, String)> = Vec::new();
        let readings = self.readings(self.files_over(work));
        for path in &work.paths {
            let target = self.cwd.join(path);
            if (self.state().allowed).contains(&target.display().to_string()) {
                continue;
            }
            let rule = match super::is_instruction_file(path) {
                true => Some("it holds the repository's rules".to_owned()),
                false => (readings.iter())
                    .flat_map(|reading| reading.rules.iter())
                    .find(|rule| rule.closes(&target))
                    .map(super::Rule::quoted),
            };
            if let Some(rule) = rule {
                held.push((path.display().to_string(), rule));
            }
        }
        if held.is_empty() {
            return Vec::new();
        }
        let causes: Vec<Option<String>> = (held.iter())
            .map(|(path, _)| self.cause(work, path))
            .collect();
        let unknown = (held.iter().zip(&causes))
            .filter(|(_, cause)| cause.is_none())
            .map(|((path, _), _)| path.as_str());
        let found = self.look_further(&unknown.collect::<Vec<_>>());
        let rows: Vec<String> = (held.iter().zip(causes))
            .map(|((path, rule), cause)| {
                let cause = cause.or_else(|| found.get(path.as_str()).cloned());
                let cause = cause.unwrap_or_else(|| "nothing recorded says why".to_owned());
                format!("{path}: {cause}. The rule: {rule}")
            })
            .collect();
        let what = format!(
            "These files changed, and a rule closes them. Keep the changes? No puts them back as they were.\n{}",
            rows.join("\n")
        );
        match self.approve("Keep changes to protected files", &what) {
            Approval::Yes => {
                let keys = held.iter().map(|(path, _)| self.cwd.join(path).display().to_string());
                self.state().allowed.extend(keys);
                Vec::new()
            }
            Approval::No => {
                let kept: Vec<String> = (held.iter())
                    .filter_map(|(path, _)| self.put_back(work, path).err())
                    .collect();
                let names: Vec<&str> = held.iter().map(|(path, _)| path.as_str()).collect();
                let done = "The user kept the rule, so these are back as they were";
                let mut out = vec![format!("{done}: {}. Do the work without them.", names.join(", "))];
                out.extend(kept);
                out
            }
            Approval::Nobody => (rows.into_iter())
                .map(|row| {
                    format!("{row}\nNobody can be asked to allow it: undo it if you made it, and otherwise leave it and report it.")
                })
                .collect(),
        }
    }

    /// Other chats' records are read only on a yes: the first look was at this one and at git.
    fn look_further<'a>(&self, unknown: &[&'a str]) -> BTreeMap<&'a str, String> {
        if unknown.is_empty() {
            return BTreeMap::new();
        }
        let what = format!(
            "{} changed, and neither this chat nor git says why. Look in this project's other chats on this machine?",
            unknown.join(", ")
        );
        match self.approve("Look further", &what) {
            Approval::Yes => (unknown.iter())
                .filter_map(|path| Some((*path, self.other_chats(path)?)))
                .collect(),
            Approval::No | Approval::Nobody => BTreeMap::new(),
        }
    }

    fn put_back(&self, work: &Work, path: &str) -> Result<(), String> {
        let (store, from, _) = work
            .trees
            .as_ref()
            .ok_or("no snapshot to put it back from")?;
        (store.put_back(from, path))
            .map_err(|error| format!("{path} could not be put back: {error}"))
    }

    /// Every instruction file that speaks to something this work changed.
    fn files_over(&self, work: &Work) -> Vec<PathBuf> {
        let touched = (work.paths.iter())
            .flat_map(|path| super::descendant_files(&self.cwd, &self.cwd.join(path)));
        let files: BTreeSet<PathBuf> = (super::instruction_files(&self.cwd).into_iter())
            .chain(touched)
            .collect();
        files.into_iter().collect()
    }

    fn ruled(&self, work: &Work) -> Verdict {
        if let Some((at, verdict)) = &self.state().finish.ruled
            && *at == work.now
        {
            return verdict.clone();
        }
        let files = self.files_over(work);
        let guides: Vec<Guide> = (files.iter())
            .filter_map(|path| {
                let name = path.strip_prefix(super::root_of(&self.cwd)).unwrap_or(path);
                let body = super::committed_text(path)?;
                Some(Guide {
                    name: name.display().to_string(),
                    body,
                })
            })
            .collect();
        let (Some((store, from, to)), false) = (&work.trees, guides.is_empty()) else {
            return Verdict::default();
        };
        let Some(wired) = self.wired.get() else {
            return Verdict::default();
        };
        let mut verdict = match store.diff(from, to) {
            Ok(diff) => {
                let ours = (&guides[..], &work.paths[..]);
                super::judge::changes(&wired.judge, ours, diff.as_str())
            }
            Err(error) => Verdict {
                unread: vec![error.to_string()],
                ..Verdict::default()
            },
        };
        let total = verdict.findings.len();
        if total > FINDINGS {
            verdict.findings.truncate(FINDINGS);
            let next = "fix these, and the next finish names the rest";
            let row = yi_tools::cut_row(FINDINGS, total, "findings", "FINDINGS", FINDINGS, next);
            verdict.findings.push(row);
        }
        self.state().finish.ruled = Some((work.now.clone(), verdict.clone()));
        verdict
    }

    /// The repository's check, run here on the tree as it is, so its pass is nobody's word.
    fn checked(&self, stop: &CancelFlag) -> Option<String> {
        let (gate, budget_s, own) = self.state().gate.clone()?;
        let now = self.mark().0;
        if self.state().finish.green.as_ref() == Some(&now) || now == self.base()? {
            return None;
        }
        let wired = self.wired.get()?;
        if let Some(broker) = &wired.broker {
            let args = [("command".to_owned(), Value::from(gate.as_str()))];
            let args = args.into_iter().collect();
            let exec = yi_tools::ToolKind::Exec;
            let outcome =
                broker.decide_call("bash", exec, true, "harness-check", &args, Some(&gate));
            if !outcome.allowed {
                return Some(format!(
                    "The check `{gate}` was not allowed to run: {}",
                    outcome.reason
                ));
            }
        }
        let budget = budget_s.map_or(crate::goal::DEFAULT_CHECK_TIMEOUT_MS, |s| {
            s.saturating_mul(1000)
        });
        let checker = crate::goal::Checker::new(wired.broker.clone(), wired.wall.clone());
        let root = if own {
            self.cwd.clone()
        } else {
            super::root_of(&self.cwd)
        };
        match crate::goal::run_check_until(&gate, &root, budget, &checker, stop) {
            Ok(()) => {
                // A check may write files of its own (a formatter), and passes on what it left.
                let now = self.mark().0;
                self.state().finish.green = Some(now);
                None
            }
            Err(failed) => Some(format!(
                "Yi ran the repository's check, `{gate}`, and it did not pass:\n{}",
                crate::rewrite::fenced_data("check output", &failed.evidence())
            )),
        }
    }

    fn base(&self) -> Option<Mark> {
        self.state()
            .finish
            .base
            .as_ref()
            .map(|base| base.at.clone())
    }

    /// Every rule nothing could judge is said once, so the report is not read as covering it.
    fn report_unread(&self, mut unread: Vec<String>) -> Option<String> {
        unread.extend(self.state().unjudged.iter().cloned());
        let told = std::mem::replace(&mut self.state().finish.told, true);
        if unread.is_empty() || told {
            self.settle();
            return None;
        }
        Some(format!(
            "The exact checks passed, but some of this repository's rules were not judged:\n{}\nName them in the report, and do not call the work done.",
            unread.join("\n")
        ))
    }

    fn refuse(&self, problems: &[String]) -> Option<String> {
        let listed = problems.join("\n\n");
        let refusals = {
            let mut state = self.state();
            if state.finish.last_word {
                drop(state);
                self.settle();
                return None;
            }
            state.finish.refusals = state.finish.refusals.saturating_add(1);
            state.finish.refusals
        };
        if refusals <= REFUSAL_CAP {
            return Some(format!("Not finished. Fix this, then finish:\n{listed}"));
        }
        let mut shown: String = listed.chars().take(ASK_CHARS).collect();
        let total = listed.chars().count();
        if total > ASK_CHARS {
            let cap = ("characters", "ASK_CHARS", ASK_CHARS);
            let next = "the chat holds it whole";
            let row = yi_tools::cut_row(ASK_CHARS, total, cap.0, cap.1, cap.2, next);
            shown.push_str(&format!("\n{row}"));
        }
        let what = format!(
            "Yi tried to finish {refusals} times and this is still open. Finish with it open? No sends Yi back to fix it.\n{shown}"
        );
        match self.approve("Finish without passing", &what) {
            Approval::Yes => {
                self.settle();
                None
            }
            Approval::No => {
                self.state().finish.refusals = 0;
                Some(format!("The user wants this fixed, not waived:\n{listed}"))
            }
            Approval::Nobody => {
                self.state().finish.last_word = true;
                Some(format!(
                    "This is still open and nobody can be asked to waive it. End now with a report that says the work is not done, and names each of these:\n{listed}"
                ))
            }
        }
    }
}
