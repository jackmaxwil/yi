use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use tokio::sync::broadcast;
use yi_permission::{
    CatastrophicContext, ConfigRule, Decision, PermissionMode, SessionRules, ToolCall,
    canonical_command_identity, canonical_tool_identity, decide,
};
use yi_tools::hashline::types::FileOp;
use yi_tools::{CancelFlag, ToolKind};
use yi_types::event::AgentEvent;
use yi_types::permission::{
    Answerer, PermissionRecord, RuleDecision, RuleKind, SessionPermissionRule,
};

mod auto;
mod egress;
mod forge;
mod kept;
pub(crate) use kept::{job_sandbox, protected, rescoped};
mod late;
use late::{Answered, Late, stop_released};

mod ask;
pub use ask::{AskOutcome, Asker, PermissionAsk};
pub type Journal<T = PermissionRecord> = Arc<dyn Fn(T) + Send + Sync>;

const REFUSED_CAP: usize = 256;

pub struct PermissionBroker {
    sandbox: Option<yi_tools::Sandbox>,
    contained_failures: Mutex<std::collections::BTreeSet<yi_tools::SandboxRefusal>>,
    /// Shared with every child: a mode switch or a hold reaches the whole family.
    mode: Arc<Mutex<PermissionMode>>,
    config_rules: Vec<ConfigRule>,
    /// The holder's own: a child starts from a copy ([`PermissionBroker::for_child`]).
    session_rules: Mutex<SessionRules>,
    context: CatastrophicContext,
    cwd: PathBuf,
    /// The folder a child works in, which noclip reads its relative paths from.
    folder: Option<PathBuf>,
    asker: Option<Asker>,
    events: broadcast::Sender<AgentEvent>,
    /// Canonical identities of calls the user refused, so the classifier cannot overrule them.
    refused: Mutex<std::collections::VecDeque<String>>,
    confirms: AtomicU64,
    consecutive_refusals: AtomicU64,
    journal: std::sync::OnceLock<Journal>,
    /// Appends each kept rule to the holder's own session JSONL, the one ledger of them.
    rule_journal: std::sync::OnceLock<Journal<SessionPermissionRule>>,
    approver: std::sync::OnceLock<Arc<crate::classifier::Approver>>,
    stop: std::sync::OnceLock<CancelFlag>,
    agent: std::sync::OnceLock<String>,
    prompts_close_on_settle: std::sync::atomic::AtomicBool,
    /// A walled holder's retry never leaves the sandbox for a protected dir.
    walled: bool,
    /// A root launched with a wall: its calls stay in the sandbox, as a walled child's do.
    launched: bool,
    /// Nobody is attached to answer a question, so a root's `ask_user` cannot end the run.
    unattended: bool,
    egress: egress::Named,
    host_recipes: std::sync::OnceLock<Vec<yi_types::config::HostRecipe>>,
}

pub struct CallOutcome {
    pub allowed: bool,
    pub reason: String,
    pub containment: Containment,
}

/// What an allowed call runs as. Only bash reads it, and only where a sandbox exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Containment {
    /// Inside the sandbox, with these directories writable besides the holder's tree.
    Contained {
        widen: Vec<PathBuf>,
    },
    Uncontained,
}

/// Why a command must leave the sandbox (network, an install, a credential store), and whether
/// every segment must: `false` is a compound whose leaving part would carry the rest out.
pub(crate) fn leaves_sandbox(
    command: &str,
    context: &CatastrophicContext,
) -> Option<(&'static str, bool)> {
    let reads = |text: &str| {
        yi_permission::command_reads_credentials(text, context).map(|_| "credential stores")
    };
    let needs: Vec<Option<&'static str>> = yi_permission::command_segments(command)
        .iter()
        .map(|argv| yi_permission::host_need(argv).or_else(|| reads(&argv.join(" "))))
        .collect();
    // Only a strict parse splits truly: the lenient split folds `$(…)` or a newline into argv.
    let parsed = matches!(
        yi_permission::parse(command),
        yi_permission::Parsed::Segments(_)
    );
    match needs.iter().flatten().next() {
        Some(why) => Some((why, parsed && needs.iter().all(Option::is_some))),
        None => reads(command).map(|why| (why, false)),
    }
}

pub(crate) fn extract_targets(
    tool_name: &str,
    args: &Map<String, Value>,
    cwd: &Path,
) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    let mut push = |raw: &str| targets.push(yi_permission::resolve_target(raw, cwd));
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        push(path);
        // A glob walks from its literal head, so the gates judge that directory too.
        if let Some(head) = yi_tools::glob_head(path) {
            push(&head);
        }
    }
    if tool_name == "edit"
        && let Some(patch) = args.get("patch").and_then(Value::as_str)
    {
        for line in patch.lines() {
            let trimmed = line.trim();
            if let Some(inner) = trimmed
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                let path_part = inner.rsplit_once('#').map_or(inner, |(path, _)| path);
                if !path_part.is_empty() {
                    push(path_part);
                }
            }
        }
        // The tool's own parse names every path it writes: a section's `MV` destination too.
        let parsed = yi_tools::hashline::input::Patch::parse(patch, Some(cwd));
        for section in parsed.map(|patch| patch.sections).unwrap_or_default() {
            push(&section.path);
            if let Ok(Some(FileOp::Move { dest })) = section.parse().map(|parsed| parsed.file_op) {
                push(&dest);
            }
        }
    }
    targets
}

/// Invariant: a launch wall that names a loopback address leaves a contained process one
/// loopback port, the proxy's; with no proxy it is port 0, on which nothing ever listens.
pub(crate) fn narrow_loopback(profile: &mut yi_tools::Sandbox, wall: &crate::wall::Wall) {
    let egress = crate::wall::table::Effect::Egress.name();
    if wall.table.binds(egress, wall) && wall.names_loopback() {
        let port = crate::egress::Proxy::shared().map_or(0, |proxy| proxy.port());
        profile.loopback = Some(port);
    }
}

impl PermissionBroker {
    pub fn new(
        mode: PermissionMode,
        cwd: PathBuf,
        config_rules: Vec<ConfigRule>,
        asker: Option<Asker>,
        events: broadcast::Sender<AgentEvent>,
    ) -> Self {
        Self {
            sandbox: None,
            contained_failures: Mutex::new(std::collections::BTreeSet::new()),
            mode: Arc::new(Mutex::new(mode)),
            config_rules,
            session_rules: Mutex::new(SessionRules::new()),
            context: CatastrophicContext::detect(&cwd),
            cwd,
            folder: None,
            asker,
            events,
            confirms: AtomicU64::new(0),
            consecutive_refusals: AtomicU64::new(0),
            refused: Mutex::new(std::collections::VecDeque::new()),
            journal: std::sync::OnceLock::new(),
            rule_journal: std::sync::OnceLock::new(),
            approver: std::sync::OnceLock::new(),
            stop: std::sync::OnceLock::new(),
            agent: std::sync::OnceLock::new(),
            prompts_close_on_settle: std::sync::atomic::AtomicBool::new(false),
            walled: false,
            launched: false,
            unattended: false,
            egress: egress::Named::default(),
            host_recipes: std::sync::OnceLock::new(),
        }
    }

    pub fn set_journal(&self, journal: Journal) {
        let _first_wiring_wins = self.journal.set(journal);
    }

    pub fn set_stop(&self, stop: CancelFlag) {
        let _first_wiring_wins = self.stop.set(stop);
    }

    pub fn set_approver(&self, approver: Arc<crate::classifier::Approver>) {
        let _first_wiring_wins = self.approver.set(approver);
    }

    pub fn prompts_close_on_settle(&self) {
        self.prompts_close_on_settle.store(true, Ordering::Relaxed);
    }

    pub fn asks_close_on_settle(&self) -> bool {
        self.prompts_close_on_settle.load(Ordering::Relaxed)
    }

    fn settle(&self, tool_call_id: &str, ask: &PermissionAsk<'_>, allowed: bool, by: Answerer) {
        self.resolved(tool_call_id, allowed);
        if let Some(journal) = self.journal.get() {
            journal(PermissionRecord {
                tool_call_id: tool_call_id.to_owned(),
                title: ask.title.to_owned(),
                description: ask.text(),
                allowed,
                by,
                extra: std::collections::BTreeMap::new(),
            });
        }
    }

    fn journal_decision(
        &self,
        tool_call_id: &str,
        ask: &PermissionAsk<'_>,
        allowed: bool,
        by: Answerer,
    ) {
        if let Some(journal) = self.journal.get() {
            journal(PermissionRecord {
                tool_call_id: tool_call_id.to_owned(),
                title: ask.title.to_owned(),
                description: ask.text(),
                allowed,
                by,
                extra: std::collections::BTreeMap::new(),
            });
        }
    }

    fn resolved(&self, tool_call_id: &str, allowed: bool) {
        let _ = self.events.send(AgentEvent::PermissionResolved {
            tool_call_id: tool_call_id.to_owned(),
            allowed,
        });
    }

    /// The sandbox that makes containment real. Without one, a contained
    /// decision degrades to a question.
    #[must_use]
    pub fn with_unattended(mut self, unattended: bool) -> Self {
        self.unattended = unattended;
        self
    }

    #[must_use]
    pub fn with_wall(mut self, wall: &crate::wall::Wall) -> Self {
        self.launched = !wall.is_empty();
        self
    }

    pub fn unattended(&self) -> bool {
        self.unattended || self.mode() != PermissionMode::Ask
    }

    pub(crate) fn attended(&self) -> bool {
        !self.unattended && self.asker.is_some()
    }

    pub fn with_sandbox(mut self, sandbox: Option<yi_tools::Sandbox>) -> Self {
        self.sandbox = sandbox;
        self
    }

    pub fn sandbox(&self) -> Option<&yi_tools::Sandbox> {
        self.sandbox.as_ref()
    }

    pub fn note_containment_failure(&self, refusal: yi_tools::SandboxRefusal) -> Option<String> {
        if self.mode() == PermissionMode::Auto {
            let reason = match &refusal {
                yi_tools::SandboxRefusal::Path(path) => {
                    format!("sandbox refused writing {}", path.display())
                }
                yi_tools::SandboxRefusal::Scopes(scopes) => {
                    format!("sandbox refused {}", scopes.join(" "))
                }
            };
            let circuit = self.note_auto_refusal();
            return Some(format!(
                "{reason}\nrecoverable_by: agent\nremedy: Move the refused write under the working tree or tmp, then retry once.{circuit}"
            ));
        }
        if let Ok(mut failures) = self.contained_failures.lock() {
            failures.insert(refusal);
        }
        None
    }

    fn retried_refusal(&self, command: Option<&str>) -> Option<yi_tools::SandboxRefusal> {
        let (sandbox, command) = (self.sandbox.as_ref()?, command?);
        let failures = self.contained_failures.lock().ok()?;
        // The deepest refused path: a refusal at `~/x` would otherwise claim every retry in home.
        (failures.iter())
            .filter(|refusal| refusal.retried_by(sandbox, &self.cwd, command))
            .max_by_key(|refusal| match refusal {
                yi_tools::SandboxRefusal::Path(path) => path.components().count(),
                yi_tools::SandboxRefusal::Scopes(_) => 0,
            })
            .cloned()
    }

    fn containment_with(&self, refused: Option<PathBuf>) -> Containment {
        let mut widen = self.kept_writes();
        widen.extend(refused);
        Containment::Contained { widen }
    }

    /// An allowed bash call runs contained unless it must leave (#600 stage 2b); `Err` asks, as a
    /// refused contained call does, save the session pass a kept rule gives a pathless refusal.
    fn allowed_outcome(
        &self,
        command: Option<&str>,
        refusal: Option<&yi_tools::SandboxRefusal>,
        passed: bool,
        reason: String,
    ) -> Result<CallOutcome, String> {
        let outside = |reason: String| CallOutcome {
            allowed: true,
            reason,
            containment: Containment::Uncontained,
        };
        let Some(command) = command.filter(|_| self.sandbox.is_some()) else {
            return Ok(outside(reason));
        };
        match leaves_sandbox(command, &self.context) {
            Some((why, _)) if self.kept_inside() => {
                return Ok(CallOutcome {
                    allowed: true,
                    reason: format!("{reason}; {}", crate::gate::held_inside(why)),
                    containment: self.containment_with(None),
                });
            }
            Some((why, true)) => {
                return Ok(outside(format!(
                    "{reason}; it runs outside the sandbox ({why})"
                )));
            }
            Some((why, false)) => {
                return Err(format!(
                    "part of the command must run outside the sandbox ({why}) and would take the rest with it ({reason})"
                ));
            }
            None => {}
        }
        match refusal {
            None => Ok(CallOutcome {
                allowed: true,
                reason,
                containment: self.containment_with(None),
            }),
            Some(yi_tools::SandboxRefusal::Scopes(_)) if passed => Ok(outside(format!(
                "{reason}; it runs outside the sandbox (an \"always\" kept this exact command after a refusal naming no path)"
            ))),
            Some(_) => Err(format!(
                "the sandbox refused its last contained run ({reason})"
            )),
        }
    }

    /// What approving a bash call runs as, and the clause its question adds: a call needing the
    /// network or a credential store leaves; a refused write's retry widens by its unprotected dir.
    fn approved_containment(
        &self,
        command: Option<&str>,
        refusal: Option<&yi_tools::SandboxRefusal>,
    ) -> (Containment, String) {
        let (Some(sandbox), Some(command)) = (&self.sandbox, command) else {
            return (Containment::Uncontained, String::new());
        };
        let outside = |why: &str| {
            let note = format!("; approving runs this one call outside the sandbox ({why})");
            (Containment::Uncontained, note)
        };
        if let Some((why, _)) = leaves_sandbox(command, &self.context) {
            if self.kept_inside() {
                let note = format!("; {}", crate::gate::held_inside(why));
                return (self.containment_with(None), note);
            }
            return outside(why);
        }
        match refusal {
            None => (self.containment_with(None), String::new()),
            Some(yi_tools::SandboxRefusal::Scopes(_)) => outside("the refusal named no path"),
            Some(yi_tools::SandboxRefusal::Path(path)) => {
                let dir = path.parent().unwrap_or(path);
                let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
                if protected(Some(sandbox), &dir) {
                    return outside(&format!("`{}` is protected", dir.display()));
                }
                let note = format!("; approving widens this run by `{}`", dir.display());
                (self.containment_with(Some(dir)), note)
            }
        }
    }

    /// A contained call's profile: the holder's tree (a child's broker keeps its parent's cwd),
    /// the approved directories, and the wall, enforced rather than read off the command text.
    pub fn sandbox_for(
        &self,
        cwd: &Path,
        wall: &crate::wall::Wall,
        widen: &[PathBuf],
    ) -> Result<Option<yi_tools::Sandbox>, String> {
        if self.mode() == PermissionMode::Yolo {
            return Ok(None);
        }
        let Some(base) = self.sandbox.as_ref() else {
            return Ok(None);
        };
        let profile = match std::env::var_os("HOME").filter(|_| cwd != self.cwd) {
            Some(home) => yi_tools::Sandbox {
                deny_read: base.deny_read.clone(),
                host_owned: base.host_owned.clone(),
                ..yi_tools::Sandbox::for_workspace(cwd, Path::new(&home), None)
                    .with_caches(Path::new(&home))
            },
            None => base.clone(),
        };
        let mut profile = if self.mode() != PermissionMode::Yolo {
            self.scoped(profile, cwd)?
        } else {
            profile
        };
        profile.network = self.held_network(wall);
        profile.writable.extend_from_slice(widen);
        if self.mode() != PermissionMode::Yolo {
            wall.clone().everywhere(None).fence(&mut profile)?;
            narrow_loopback(&mut profile, wall);
        }
        Ok(Some(profile))
    }

    /// A question with no tool call behind it, asked once and answered once: an allow-always
    /// is an allow-once here, so a confirmation never becomes a standing rule.
    pub fn confirm(&self, ask: &PermissionAsk<'_>) -> AskOutcome {
        self.confirm_judged(ask, None).0
    }

    /// Whether a file the model writes could be allowed. With nobody to ask, only a rule given
    /// ahead lets one through, and any allow rule counts, one that names a read included.
    pub(crate) fn can_write(&self) -> bool {
        let given = |rule: &ConfigRule| rule.action == yi_permission::ConfigRuleAction::Allow;
        let kept = |rule: &SessionPermissionRule| rule.decision == RuleDecision::Allow;
        self.can_confirm()
            || self.config_rules.iter().any(given)
            || (self.session_rules.lock()).is_ok_and(|rules| rules.state().rules.iter().any(kept))
    }

    pub fn is_noclip(&self) -> bool {
        self.mode() == PermissionMode::NoClip
    }

    pub fn mode(&self) -> PermissionMode {
        *self
            .mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn set_mode_and_fragment(&self, mode: PermissionMode, session: &crate::AgentSession) {
        let service = session.kernel_service();
        let opens = || service.as_ref().map(|service| service.openness());
        let before = opens();
        self.set_mode(mode);
        // Invariant: nothing runs on past a stricter mode. A looser one ends no work: the next cell
        // gets a kernel of its own, and jobs begun under the stricter one go on.
        let stricter = (before.zip(opens())).is_some_and(|(was, now)| now.stricter_than(was));
        if stricter
            && let Some(service) = service
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let why = format!(
                "the permission mode became {}",
                format!("{mode:?}").to_lowercase()
            );
            handle.spawn(async move { service.kill(&why).await });
        }
        if let Some(host) = session.extensions()
            && let Ok(mut host) = host.lock()
        {
            host.attach(
                crate::ext::Slot::new(crate::ext::Rank::Mode, "permission"),
                yi_permission::mode_fragment(mode).to_owned(),
            );
        }
    }
    pub fn set_mode(&self, mode: PermissionMode) {
        *self
            .mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = mode;
    }

    /// Headless, an Ask degrades to a denial carrying the evidence, never a
    /// silent terminal error.
    pub fn decide_call(
        &self,
        tool_name: &str,
        kind: ToolKind,
        irreversible: bool,
        tool_call_id: &str,
        args: &Map<String, Value>,
        preview: Option<&str>,
    ) -> CallOutcome {
        let call = (tool_name, kind, irreversible, tool_call_id, false);
        self.judge_call(call, args, preview)
    }

    /// Judge a command supplied by a connected client, preserving that client's consent surface.
    pub fn decide_client_call(
        &self,
        tool_name: &str,
        kind: ToolKind,
        irreversible: bool,
        tool_call_id: &str,
        args: &Map<String, Value>,
        preview: Option<&str>,
    ) -> CallOutcome {
        self.judge(
            (tool_name, kind, irreversible, tool_call_id, true),
            args,
            preview,
            true,
        )
    }

    /// [`Self::decide_call`] that never asks: a verdict that would ask is a refusal naming why,
    /// so no answer given to one caller becomes a session rule another caller's call inherits.
    pub fn decide_unasked(
        &self,
        tool_name: &str,
        kind: ToolKind,
        args: &Map<String, Value>,
    ) -> CallOutcome {
        self.judge(
            (tool_name, kind, false, tool_name, false),
            args,
            None,
            false,
        )
    }

    pub(crate) fn judge_call(
        &self,
        call: (&str, ToolKind, bool, &str, bool),
        args: &Map<String, Value>,
        preview: Option<&str>,
    ) -> CallOutcome {
        self.judge(call, args, preview, true)
    }

    fn judge(
        &self,
        call: (&str, ToolKind, bool, &str, bool),
        args: &Map<String, Value>,
        preview: Option<&str>,
        asks: bool,
    ) -> CallOutcome {
        let outcome = self.judge_inner(call, args, preview, asks);
        if outcome.allowed {
            self.consecutive_refusals.store(0, Ordering::SeqCst);
        }
        outcome
    }

    fn judge_inner(
        &self,
        (tool_name, kind, irreversible, tool_call_id, lent): (&str, ToolKind, bool, &str, bool),
        args: &Map<String, Value>,
        preview: Option<&str>,
        asks: bool,
    ) -> CallOutcome {
        let own = self.folder.as_ref().filter(|_| self.is_noclip());
        let cwd = own.unwrap_or(&self.cwd);
        let context = &CatastrophicContext {
            working_dir: own.or(self.context.working_dir.as_ref()).cloned(),
            ..self.context.clone()
        };
        let command = if tool_name == "bash" {
            args.get("command").and_then(Value::as_str)
        } else {
            None
        };
        if self.mode() == PermissionMode::Ask
            && let Some(outcome) = self.host_recipe(command)
        {
            return outcome;
        }
        let cwd_text = self.cwd.to_string_lossy().into_owned();
        let (rule_kind, canonical, display) = match command {
            Some(command) => (
                RuleKind::Command,
                canonical_command_identity(command, &cwd_text),
                command.to_owned(),
            ),
            None => {
                let arguments_json =
                    serde_json::to_string(&Value::Object(args.clone())).unwrap_or_default();
                let display = args
                    .get("path")
                    .and_then(Value::as_str)
                    .map(|path| format!("{tool_name} {path}"))
                    .unwrap_or_else(|| tool_name.to_owned());
                (
                    RuleKind::StructuredTool,
                    canonical_tool_identity(tool_name, &arguments_json),
                    display,
                )
            }
        };
        let mut targets = extract_targets(tool_name, args, cwd);
        targets.retain(|_| !lent);
        let workspace = yi_permission::lexical_normalize(&self.cwd);
        let call = ToolCall {
            tool_name,
            // Invariant: a ledger tool takes no path argument and writes only inside the
            // plans directory under a lease, so there is no target to adjudicate.
            reads_only: matches!(kind, ToolKind::Read | ToolKind::Ledger),
            irreversible,
            in_workspace: !targets.is_empty()
                && targets
                    .iter()
                    .all(|target| yi_permission::lexical_normalize(target).starts_with(&workspace)),
            rule_kind,
            canonical: &canonical,
            display: &display,
            targets: &targets,
            command,
        };
        let session_rules = self
            .session_rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A cell is judged for this too: where no sandbox exists, the kernel has the user's whole reach.
        let cell = (args.get("code").and_then(Value::as_str)).filter(|_| tool_name == "ipython");
        let reads_kept =
            !self.mode().runs_open() && cell.is_some_and(yi_permission::command_reads_kept);
        let hit = cell.filter(|_| self.is_noclip()).and_then(|code| {
            let shell = yi_tools::shell_cell(code);
            (shell.and_then(|lines| yi_permission::command_destroys_home(&lines, context)))
                .or_else(|| yi_permission::cell_destroys_home(code, context))
        });
        let (mode, rules) = (self.mode(), &self.config_rules);
        let decision = match hit {
            _ if reads_kept => yi_permission::keychain_denial(),
            Some(hit) => yi_permission::home_denial(&hit),
            None => decide(&call, mode, rules, &session_rules, context),
        };
        if self.mode().runs_open() {
            drop(session_rules);
            // Invariant: a holder given a wall or a scope keeps it in noclip, so a mode switch lifts
            // no limit a session or a running child was given.
            let (containment, place) = match self.contains() {
                true => (
                    self.containment_with(None),
                    "held in the sandbox by its limits",
                ),
                false => (Containment::Uncontained, "uncontained with open network"),
            };
            let label = crate::gate::mode_label(self.mode());
            return match decision {
                Decision::Deny {
                    reason,
                    recoverable_by,
                    remedy,
                } => self.refusal(reason, recoverable_by, remedy),
                other => CallOutcome {
                    allowed: true,
                    reason: match other {
                        Decision::Allow { reason } => {
                            format!("{reason}; allowed by {label} mode, {place}")
                        }
                        _ => format!("allowed by {label} mode, {place}"),
                    },
                    containment,
                },
            };
        }
        let decision = if self.mode() == PermissionMode::Ask {
            self.forge_gate(command, decision)
        } else {
            decision
        };
        let passed = self.mode() == PermissionMode::Ask
            && session_rules.decision_for(rule_kind, &canonical) == Some(RuleDecision::Allow);
        drop(session_rules);
        let refusal = self.retried_refusal(command);
        if let Some(refused) = self.walled_retry(command, refusal.as_ref()) {
            return self.denied(refused);
        }
        let mut split = None;
        let (title, description, _reviewable, _reason) = match decision {
            Decision::Allow { reason } if self.mode() == PermissionMode::Auto => {
                match self.allowed_outcome(command, refusal.as_ref(), passed, reason) {
                    Ok(outcome) => return outcome,
                    Err(reason) => {
                        return self.refusal(
                            reason,
                            yi_permission::RecoverableBy::Agent,
                            "Split host-needed and ordinary segments into separate calls, or keep the write under the working tree.".to_owned(),
                        );
                    }
                }
            }
            Decision::Allow { reason } => {
                split = (command.and_then(|command| leaves_sandbox(command, &self.context)))
                    .filter(|(_, every)| !every)
                    .map(|(why, _)| why);
                match self.allowed_outcome(command, refusal.as_ref(), passed, reason) {
                    Ok(outcome) => return outcome,
                    Err(reason) => (
                        format!("{tool_name} requires permission"),
                        format!("{reason}: {display}"),
                        true,
                        reason,
                    ),
                }
            }
            Decision::Deny {
                reason,
                recoverable_by,
                remedy,
            } => return self.refusal(reason, recoverable_by, remedy),
            Decision::Contain { reason } if self.mode() == PermissionMode::Auto => {
                return self.auto_uncertain(reason);
            }
            Decision::Contain { reason } => (
                format!("{tool_name} requires permission"),
                format!("{reason}: {display}"),
                true,
                reason,
            ),
            Decision::Ask {
                title,
                description,
                reviewable,
            } => (title, description.clone(), reviewable, description),
        };
        if !asks {
            let never =
                "a call that never asks is refused here, and only an allow rule lets it through";
            return self.denied(format!("{description}; {never}"));
        }
        let (containment, note) = self.approved_containment(command, refusal.as_ref());
        // An "always" on a widened retry keeps the directory, never a rule that would run the
        // command itself outside the sandbox.
        let pathless =
            command.is_some_and(|command| leaves_sandbox(command, &self.context).is_none());
        let kept = match (&containment, &refusal) {
            (Containment::Contained { widen, .. }, Some(yi_tools::SandboxRefusal::Path(_))) => {
                widen.last().map(|dir| yi_permission::write_grant(dir))
            }
            (Containment::Uncontained, Some(yi_tools::SandboxRefusal::Scopes(_))) if pathless => {
                Some(yi_permission::Grant {
                    kind: rule_kind,
                    canonical: canonical.clone(),
                    label: "this exact command, outside the sandbox, for the rest of this session"
                        .to_owned(),
                })
            }
            _ => None,
        };
        let grants = match &kept {
            Some(grant) => vec![grant.clone()],
            None => yi_permission::grants(&call, &self.context),
        };
        let outcome = self.gated_ask(
            &PermissionAsk {
                title: &title,
                description: &format!("{description}{note}"),
                patch: preview,
                changes: &targets,
                grants: &grants,
                tool_call_id: Some(tool_call_id),
                stop: self.stop.get(),
                agent: self.agent.get().map(String::as_str),
            },
            (rule_kind, &canonical, &display),
        );
        if !outcome.allowed {
            return match (split, &refusal) {
                (Some(why), _) if self.asker.is_none() => {
                    self.denied(crate::gate::headless_split(why))
                }
                (None, Some(refusal)) if self.asker.is_none() => self.denied(
                    crate::gate::headless_refusal(self.sandbox.as_ref(), refusal),
                ),
                _ => crate::gate::named_rule(outcome, self.asker.is_none(), (tool_name, &display)),
            };
        }
        if let (Some(grant), Some(refusal), Containment::Contained { .. }) =
            (&kept, &refusal, &containment)
            && self.keeps(grant)
            && let Ok(mut failures) = self.contained_failures.lock()
        {
            failures.remove(refusal);
        }
        CallOutcome {
            allowed: true,
            reason: format!("{}{note}", outcome.reason),
            containment,
        }
    }

    /// The line an allowed bash call's result carries when it ran outside a sandbox that exists, or
    /// stayed in it, needing to leave, because a wall or a scope holds it: said where the model reads.
    pub fn outside_notice(
        &self,
        tool_name: &str,
        args: &Map<String, Value>,
        outcome: &CallOutcome,
    ) -> Option<String> {
        let outside = outcome.allowed && outcome.containment == Containment::Uncontained;
        // A `job=N` wait or kill runs no command, so it ran nowhere.
        let command = (args.get("command").and_then(Value::as_str)).filter(|_| tool_name == "bash");
        let promised = command.is_some() && self.contains();
        if outside && promised {
            return Some(format!("sandbox: {}", outcome.reason));
        }
        let leaving = command.and_then(|command| leaves_sandbox(command, &self.context));
        let held = leaving.filter(|_| outcome.allowed && self.kept_inside());
        held.map(|(why, _)| format!("sandbox: {}", crate::gate::held_inside(why)))
    }

    fn keeps(&self, grant: &yi_permission::Grant) -> bool {
        self.session_rules.lock().is_ok_and(|rules| {
            rules.decision_for(grant.kind, &grant.canonical) == Some(RuleDecision::Allow)
        })
    }

    fn gated_ask(
        &self,
        ask: &PermissionAsk<'_>,
        (rule_kind, canonical, display): (RuleKind, &str, &str),
    ) -> CallOutcome {
        self.run_ask(
            ask,
            ask.tool_call_id.unwrap_or_default(),
            rule_kind,
            canonical,
            display,
            None,
        )
    }

    pub fn ask_secret(&self, title: &str, description: &str) -> bool {
        match self.mode() {
            PermissionMode::Yolo | PermissionMode::NoClip => return true,
            PermissionMode::Auto => return false,
            PermissionMode::Ask => {}
        }
        let ask = PermissionAsk {
            stop: None,
            agent: None,
            title,
            description,
            patch: None,
            changes: &[],
            grants: &[],
            tool_call_id: None,
        };
        self.asker
            .as_ref()
            .is_some_and(|asker| asker(&ask).allows())
    }
    fn denied(&self, reason: String) -> CallOutcome {
        CallOutcome {
            allowed: false,
            reason,
            containment: Containment::Uncontained,
        }
    }

    /// Past [`REFUSED_CAP`] the oldest refusal is forgotten, and only that one: a forgotten
    /// refusal only lets the classifier judge that call again.
    fn remember_refusal(&self, canonical: &str, refused: bool) {
        let mut set = self
            .refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set.retain(|known| known != canonical);
        if !refused {
            return;
        }
        if set.len() >= REFUSED_CAP {
            set.pop_front();
        }
        set.push_back(canonical.to_owned());
    }

    fn run_ask(
        &self,
        ask: &PermissionAsk<'_>,
        tool_call_id: &str,
        rule_kind: RuleKind,
        canonical: &str,
        display: &str,
        late: Option<Late<'_>>,
    ) -> CallOutcome {
        let rendered = ask.text();
        let _ = self.events.send(AgentEvent::PermissionRequested {
            tool_call_id: tool_call_id.to_owned(),
            title: ask.title.to_owned(),
            description: rendered.clone(),
        });
        let outcome = match &self.asker {
            Some(_) => {
                let answered = late.and_then(|late| self.late(ask, &late));
                let answered = self.answered_or_person(ask, answered);
                let (outcome, safe) = self.settle_answered(tool_call_id, ask, answered);
                if let Some(safe) = safe {
                    return CallOutcome {
                        allowed: true,
                        reason: format!(
                            "allowed by the classifier once no one answered (P(safe) {safe:.2})"
                        ),
                        containment: Containment::Uncontained,
                    };
                }
                outcome
            }
            None => {
                self.settle(tool_call_id, ask, false, Answerer::Nobody);
                let asked = yi_permission::Decision::Ask {
                    title: ask.title.to_owned(),
                    description: rendered,
                    reviewable: false,
                };
                return CallOutcome {
                    allowed: false,
                    containment: Containment::Uncontained,
                    reason: crate::gate::Report::reason_of(&crate::gate::compile_ask(asked, false)),
                };
            }
        };
        let allowed = outcome.allows();
        self.remember_refusal(canonical, !allowed);
        if let AskOutcome::AllowAlways(index) = outcome {
            self.keep_grant(ask.grants.get(index), rule_kind, canonical, display);
        }
        let reason = if allowed {
            "allowed by user".to_owned()
        } else {
            format!("The user denied this call. {rendered}")
        };
        CallOutcome {
            allowed,
            reason,
            containment: Containment::Uncontained,
        }
    }

    fn answered_or_person(&self, ask: &PermissionAsk<'_>, answered: Option<Answered>) -> Answered {
        answered.unwrap_or_else(|| {
            let outcome = self.asker.as_ref().map_or(AskOutcome::Reject, |a| a(ask));
            let stopped = stop_released(ask);
            Answered::Person { outcome, stopped }
        })
    }
}
