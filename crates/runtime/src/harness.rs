//! The attached repository's own committed instruction files, followed: read by a model, held at the
//! call where a line closes a path or governs a command, and read against the finished changes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use serde_json::{Map, Value};
use yi_tools::GATES;

use crate::ext::git_root;
use crate::permission::{PermissionAsk, PermissionBroker};

mod finish;
mod judge;
mod reading;
mod trace;

pub use judge::JudgeFn;
use reading::{Kind, Reading, Rule};

const INSTRUCTION_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];

pub fn ancestor_dirs(cwd: &Path) -> Vec<PathBuf> {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut dirs = vec![root.clone()];
    let Ok(rel) = cwd.strip_prefix(&root) else {
        if cwd != root {
            dirs.push(cwd.to_path_buf());
        }
        return dirs;
    };
    let mut cur = root;
    for part in rel.components() {
        cur.push(part);
        dirs.push(cur.clone());
    }
    dirs
}

pub fn instruction_files(cwd: &Path) -> Vec<PathBuf> {
    files_in(&ancestor_dirs(cwd))
}

pub fn descendant_files(cwd: &Path, target: &Path) -> Vec<PathBuf> {
    let dir = if target.is_dir() {
        target.to_path_buf()
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.to_path_buf())
    };
    let mut dirs = Vec::new();
    let mut cur = dir;
    loop {
        if cur.starts_with(cwd) && cur != cwd {
            dirs.push(cur.clone());
        }
        if cur == cwd || !cur.starts_with(cwd) {
            break;
        }
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    dirs.reverse();
    files_in(&dirs)
}

fn files_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        for name in INSTRUCTION_FILES {
            let path = dir.join(name);
            if path.is_file() {
                found.push(path);
            }
        }
    }
    found
}

/// The file's text at `HEAD`, whatever the working copy says: an edit nobody committed neither adds a
/// rule nor lifts one.
fn committed_text(path: &Path) -> Option<String> {
    let root = path.parent().and_then(git_root)?;
    let name = path.strip_prefix(&root).ok()?.to_string_lossy();
    crate::lane::git(&root, &["show", &format!("HEAD:{name}")]).ok()
}

fn root_of(cwd: &Path) -> PathBuf {
    git_root(cwd).unwrap_or_else(|| cwd.to_path_buf())
}

/// The check a file at the root implies, where no instruction file names one.
fn check_by_file(cwd: &Path) -> Option<String> {
    let root = root_of(cwd);
    (GATES.iter()).find_map(|(file, command)| root.join(file).is_file().then(|| (*command).into()))
}

/// The repository's check by the words of its instruction files, before any model has read them.
pub fn discover_gate(cwd: &Path) -> Option<String> {
    let readings: Vec<Arc<Reading>> = (instruction_files(cwd).iter())
        .filter_map(|path| Some((path, committed_text(path)?)))
        .map(|(path, body)| {
            Arc::new(Reading {
                rules: reading::matched(path, &body),
                read: false,
            })
        })
        .collect();
    reading::check_of(&readings).or_else(|| check_by_file(cwd))
}

pub fn reminder(cwd: &Path, target: Option<&Path>) -> String {
    let files = match target {
        Some(path) => {
            let mut all = instruction_files(cwd);
            all.extend(descendant_files(cwd, path));
            all
        }
        None => instruction_files(cwd),
    };
    let Some(path) = files.last() else {
        return "No instruction file applies. Follow the existing code, then portable core practice.".to_owned();
    };
    let Ok(body) = std::fs::read_to_string(path) else {
        return format!("Could not read {}.", path.display());
    };
    let mut lines: Vec<&str> = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let total = lines.len();
    const KEEP: usize = 12;
    if lines.len() > KEEP {
        lines.truncate(KEEP);
    }
    let mut text = format!("Harness {}:\n{}", path.display(), lines.join("\n"));
    if total > KEEP {
        text.push_str(&format!(
            "\n[kept {KEEP} of {total}; cap reminder {KEEP}; read {}]",
            path.display()
        ));
    }
    text
}

fn is_instruction_file(path: &Path) -> bool {
    (path.file_name().and_then(|name| name.to_str()))
        .is_some_and(|name| INSTRUCTION_FILES.contains(&name))
}

/// What a session lends its harness once it is built.
pub struct Wired {
    pub home: PathBuf,
    pub broker: Option<Arc<PermissionBroker>>,
    pub wall: crate::wall::Wall,
    pub judge: JudgeFn,
    pub store: Arc<dyn Fn() -> Option<yi_session::SharedSession> + Send + Sync>,
}

#[derive(Default)]
struct State {
    /// The check to run and its seconds, and whether the user's config named it.
    gate: Option<(String, Option<u64>, bool)>,
    readings: BTreeMap<PathBuf, (String, Arc<Reading>)>,
    /// Calls refused once, so the same call again asks the user.
    denied: BTreeSet<String>,
    /// What the user allowed, until the changes it was for are settled.
    allowed: BTreeSet<String>,
    /// Each command judged, and the rule it broke.
    judged: BTreeMap<String, Option<String>>,
    unjudged: BTreeSet<String>,
    finish: finish::Stretch,
}

pub(crate) enum Approval {
    Yes,
    No,
    Nobody,
}

/// One session's hold on its repository's rules. A child is lent its parent's, with its own cwd.
pub struct Harness {
    cwd: PathBuf,
    wired: OnceLock<Wired>,
    classifier: OnceLock<crate::classifier::Sidecar>,
    state: Mutex<State>,
}

impl Harness {
    pub fn new(cwd: &Path) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            wired: OnceLock::new(),
            classifier: OnceLock::new(),
            state: Mutex::default(),
        }
    }

    pub fn wire(&self, wired: Wired) {
        let _the_first_session_owns_it = self.wired.set(wired);
    }

    pub(crate) fn classify_with(&self, sidecar: crate::classifier::Sidecar) {
        let _one_classifier_a_session = self.classifier.set(sidecar);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user's own `check.gate`, which stands over any check the repository names.
    pub fn set_gate(&self, command: String, budget_s: Option<u64>) {
        self.state().gate = Some((command, budget_s, true));
    }

    fn found_gate(&self, command: Option<String>) {
        let mut state = self.state();
        if !matches!(&state.gate, Some((_, _, true))) {
            state.gate = command.map(|command| (command, None, false));
        }
    }

    /// The file as a model read it, from this session, the last one that asked, or a request now.
    fn reading(&self, path: &Path) -> Option<Arc<Reading>> {
        let body = committed_text(path)?;
        let request = reading::request(&body);
        if let Some((asked, reading)) = self.state().readings.get(path)
            && *asked == request
        {
            return Some(Arc::clone(reading));
        }
        let reading = Arc::new(self.read(path, &body, &request).unwrap_or_else(|why| {
            let why = format!("{}: {why}", path.display());
            self.state().unjudged.insert(why);
            Reading {
                rules: reading::matched(path, &body),
                read: false,
            }
        }));
        let kept = (request, Arc::clone(&reading));
        self.state().readings.insert(path.to_path_buf(), kept);
        Some(reading)
    }

    fn read(&self, path: &Path, body: &str, request: &str) -> Result<Reading, String> {
        let wired = self.wired.get().ok_or("no model is wired to read it")?;
        let kept = reading::kept_at(&wired.home, request);
        let parsed = |reply: &str| {
            let rules = reading::parse(path, body, reply)?;
            Ok(Reading { rules, read: true })
        };
        if let Ok(reply) = std::fs::read_to_string(&kept)
            && let Ok(reading) = parsed(&reply)
        {
            return Ok(reading);
        }
        let reply = (wired.judge)(request)?;
        let reading: Result<Reading, String> = parsed(&reply);
        if reading.is_ok()
            && let Some(dir) = kept.parent()
        {
            let _an_unkept_reading_is_asked_for_again =
                std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&kept, reply));
        }
        reading
    }

    fn readings(&self, files: Vec<PathBuf>) -> Vec<Arc<Reading>> {
        (files.iter())
            .filter_map(|path| self.reading(path))
            .collect()
    }

    fn over(cwd: &Path, target: &Path) -> Vec<PathBuf> {
        let mut files = instruction_files(cwd);
        files.extend(descendant_files(cwd, target));
        files
    }

    /// Asks the user in every permission mode, with no timer: a rule or a check is theirs to waive.
    fn approve(&self, title: &str, description: &str) -> Approval {
        let broker = (self.wired.get())
            .and_then(|wired| wired.broker.as_ref())
            .filter(|broker| broker.attended());
        let Some(broker) = broker else {
            return Approval::Nobody;
        };
        let ask = PermissionAsk {
            title,
            description,
            patch: None,
            changes: &[],
            grants: &[],
            tool_call_id: None,
            stop: None,
            agent: None,
        };
        match broker.confirm_by_person(&ask).allows() {
            true => Approval::Yes,
            false => Approval::No,
        }
    }

    /// Why this call breaks a rule, or none. Blocking: it may wait on a model or on the user.
    pub fn deny(
        &self,
        cwd: &Path,
        tool: &str,
        args: &Map<String, Value>,
        mutating: bool,
    ) -> Option<String> {
        match tool {
            "edit" | "write" => (crate::permission::extract_targets(tool, args, cwd).iter())
                .find_map(|target| self.deny_change(cwd, target)),
            "bash" | "ipython" if mutating => {
                let key = if tool == "bash" { "command" } else { "code" };
                self.deny_command(cwd, args.get(key)?.as_str()?)
            }
            _ => None,
        }
    }

    fn deny_change(&self, cwd: &Path, target: &Path) -> Option<String> {
        let key = target.display().to_string();
        if self.state().allowed.contains(&key) {
            return None;
        }
        if is_instruction_file(target) {
            let what = format!(
                "Let Yi change {key}? It holds the rules agents follow in this repository."
            );
            return match self.approve("Change the repository's rules", &what) {
                Approval::Yes => {
                    self.state().allowed.insert(key);
                    None
                }
                Approval::No => Some(format!(
                    "The user said no to changing {key}. Leave it as it is."
                )),
                Approval::Nobody => Some(format!(
                    "{key} holds the repository's rules, and only the user may change it. Nobody can be asked here: leave it as it is, and give the change you would make in the report."
                )),
            };
        }
        let readings = self.readings(Self::over(cwd, target));
        let rule = (readings.iter())
            .flat_map(|reading| reading.rules.iter())
            .find(|rule| rule.closes(target))?;
        self.hold(key, &format!("change {}", target.display()), &rule.quoted())
    }

    fn deny_command(&self, cwd: &Path, command: &str) -> Option<String> {
        if self.state().allowed.contains(command) {
            return None;
        }
        let broken = self.state().judged.get(command).cloned();
        let broken = match broken {
            Some(broken) => broken,
            None => self.judge_command(cwd, command),
        }?;
        self.hold(command.to_owned(), &format!("run `{command}`"), &broken)
    }

    fn judge_command(&self, cwd: &Path, command: &str) -> Option<String> {
        let readings = self.readings(instruction_files(cwd));
        let rules: Vec<&Rule> = (readings.iter())
            .flat_map(|reading| reading.rules.iter())
            .filter(|rule| matches!(rule.kind, Kind::Command(_)))
            .collect();
        if rules.is_empty() {
            return None;
        }
        if let Some(sidecar) = self.classifier.get()
            && let Ok(broken) = sidecar.breaks(command, rules.iter().map(|rule| rule.text.as_str()))
        {
            let broken = broken
                .and_then(|at| rules.get(at))
                .map(|rule| rule.quoted());
            (self.state().judged).insert(command.to_owned(), broken.clone());
            return broken;
        }
        let read = readings.iter().all(|reading| reading.read);
        let judged = (self.wired.get().filter(|_| read))
            .ok_or_else(|| "no model has read the rules".to_owned())
            .and_then(|wired| judge::command(&wired.judge, &rules, (&root_of(cwd), cwd), command));
        match judged {
            Ok(rule) => {
                let broken = rule.map(Rule::quoted);
                (self.state().judged).insert(command.to_owned(), broken.clone());
                broken
            }
            // With no reader, a command is held only to the words of a line that bans them.
            Err(why) => {
                (self.state().unjudged).insert(format!("the command `{command}`: {why}"));
                let named = |rule: &&&Rule| match &rule.kind {
                    Kind::Command(words) => !read && command.contains(words.as_str()),
                    _ => false,
                };
                rules.iter().find(named).map(|rule| rule.quoted())
            }
        }
    }

    /// The first refusal sends the work another way; the same call again is worth a person's time.
    fn hold(&self, key: String, act: &str, rule: &str) -> Option<String> {
        if self.state().denied.insert(key.clone()) {
            return Some(format!(
                "Denied by rule {rule}\nDo the work another way. If it cannot be done without this, make the same call again and the user is asked."
            ));
        }
        let what = format!("Let Yi {act} for this piece of work?\nThis rule forbids it: {rule}");
        match self.approve("Go past a rule of this repository", &what) {
            Approval::Yes => {
                self.state().allowed.insert(key);
                None
            }
            Approval::No => Some(format!(
                "The user kept the rule: {rule}\nDo the work another way."
            )),
            Approval::Nobody => Some(format!(
                "Denied by rule {rule}\nNobody can be asked here, so leave this undone and say so in the report, with the rule."
            )),
        }
    }
}

pub fn silent(cwd: &Path) -> bool {
    instruction_files(cwd).is_empty()
}
