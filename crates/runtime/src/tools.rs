use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_loop::interrupt::InterruptSignal;
use yi_loop::tool::{ToolFuture, error_tool_result};
use yi_loop::{AgentTool, ToolOutcome};
use yi_tools::{CancelFlag, Tool, ToolContext};
use yi_types::model::ToolDef;

use crate::permission::{Containment, PermissionBroker};
use crate::rules::RuleEngine;

pub const DEFERRED: [&str; 11] = [
    "advise",
    "annotate",
    "ask_user",
    "get_context",
    "offer",
    "plan",
    "session_new",
    "session_search",
    "show",
    "wait",
    "web_search",
];

pub fn is_deferred(name: &str) -> bool {
    DEFERRED.contains(&name)
}

/// The session's own tool table behind `yi://tools`; the handle is live, so a tool registered
/// after the resolver was built still appears in the index.
pub(crate) struct SessionToolIndex {
    tools: crate::kernel_tools::ToolsFn,
}

impl SessionToolIndex {
    pub(crate) fn new(tools: crate::kernel_tools::ToolsFn) -> Self {
        Self { tools }
    }

    fn row(definition: &ToolDef) -> crate::fetch::ToolRow {
        crate::fetch::ToolRow {
            whole: !is_deferred(&definition.name),
            name: definition.name.clone(),
            summary: definition
                .description
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
        }
    }
}

impl crate::fetch::ToolIndex for SessionToolIndex {
    fn rows(&self) -> Vec<crate::fetch::ToolRow> {
        (self.tools)()
            .iter()
            .map(|tool| Self::row(&tool.definition()))
            .collect()
    }
}

pub struct ToolAdapter {
    tool: Arc<dyn Tool>,
    cwd: PathBuf,
    cancelled: CancelFlag,
    permission: Option<Arc<PermissionBroker>>,
    spills: Option<PathBuf>,
    selector: Option<Arc<crate::select::Selector>>,
    transcript: Option<crate::goal::StoreHandle>,
    auto_background: Option<std::time::Duration>,
    rules: Option<Arc<crate::rules::RuleEngine>>,
    wall: crate::wall::Wall,
    ext: Option<crate::session::ExtHook>,
    job_owner: Option<yi_tools::jobs::JobOwner>,
    task_sink: Option<yi_tools::task::TaskSink>,
    waits: bool,
    rejections: std::sync::Mutex<std::collections::BTreeMap<String, u32>>,
    notices: std::sync::Mutex<std::collections::BTreeSet<&'static str>>,
    secret: crate::secret::BrokerSlot,
    handoff: Option<Arc<crate::handoff::Seat>>,
    nudge: Option<Arc<crate::advise::nudge::Nudge>>,
}

fn files_matched(name: &str, result: &yi_types::event::ToolResult) -> u32 {
    match name {
        "grep" => result
            .details
            .get("files")
            .and_then(Value::as_u64)
            .map_or(0, |files| u32::try_from(files).unwrap_or(u32::MAX)),
        _ => 0,
    }
}

/// Invariant: an empty value in a property the schema does not require is a key not sent; models
/// fill optional fields with `""` or `[]` they do not mean, and a required one is never touched.
fn unsent_empties(schema: &Value, mut args: Map<String, Value>) -> Map<String, Value> {
    // A call with no op is read by the keys it carries, so an empty one still names the op.
    if schema.pointer("/properties/op").is_some() && !args.contains_key("op") {
        return args;
    }
    let required = schema.get("required").and_then(Value::as_array);
    let required = |key: &str| required.is_some_and(|keys| keys.iter().any(|name| name == key));
    args.retain(|key, value| {
        let empty = match value {
            Value::String(text) => ["", "[]", "{}", "null"].contains(&text.trim()),
            Value::Array(items) => items.is_empty(),
            Value::Object(fields) => fields.is_empty(),
            Value::Null => true,
            Value::Bool(_) | Value::Number(_) => false,
        };
        !empty || required(key)
    });
    args
}

/// Invariant: a verdict is the tool's answer, not its failure: the call ran and a rule said no,
/// so it reaches the model unflagged and keeps its `details.errorKind`.
fn verdict_is_a_result(output: &mut yi_tools::ToolOutput) {
    let verdict = Some(yi_types::event::ToolErrorKind::Verdict.as_str());
    if yi_types::event::ToolErrorKind::from_details(&output.result.details) == verdict {
        output.is_error = false;
    }
}

/// Incident: session 01a04c94 printed 26,490 and 18,747 characters of a kernel variable, then
/// re-typed the second through `write`; a cell result past this many characters earns the line.
const LARGE_PRINT_CHARS: usize = 10_000;

fn result_text(result: &yi_types::event::ToolResult) -> String {
    yi_types::message::join_text(&result.content, "\n")
}

/// The source a bash call's text came from when it is not Yi's own: a command that runs the desktop
/// or browser program, or the shell tool's own mark on a background job that one started.
fn external_source<'a>(command: &str, details: &'a Value) -> Option<std::borrow::Cow<'a, str>> {
    if let Some(source) = yi_permission::source(command) {
        return Some(std::borrow::Cow::Borrowed(source));
    }
    details
        .get("externalSource")
        .and_then(Value::as_str)
        .map(std::borrow::Cow::Borrowed)
}

/// The predicates that hold after this call; the needles are the states the old
/// producers branched on, and one ipython needle wins, in the order they were tried.
fn facts_of(tool: &str, output: &yi_tools::ToolOutput) -> Vec<String> {
    let text = result_text(&output.result);
    let kind = yi_types::event::ToolErrorKind::from_details(&output.result.details);
    let kind = kind.unwrap_or(yi_types::event::ToolErrorKind::ToolError.as_str());
    let mut holds = vec![match output.is_error {
        true => format!("{}({kind})", yi_types::graph::RESULT_ERROR),
        false => yi_types::graph::RESULT_OK.to_owned(),
    }];
    // ponytail: CPython 3.11-3.13 wording; add a second needle if a venv rewords it.
    let needle = if text.contains("<coroutine object ") {
        Some(yi_types::graph::COROUTINE_UNAWAITED)
    } else if text.contains("can't be used in 'await' expression") {
        Some(yi_types::graph::METHOD_AWAITED)
    } else if text.contains("AttributeError")
        && text.contains("RLMSubagent")
        && text.contains("'name'")
    {
        Some(yi_types::graph::LISTING_NAME_MISSED)
    } else {
        None
    };
    if let Some(needle) = needle.filter(|_| tool == "ipython") {
        holds.push(needle.to_owned());
    }
    let shell = output.result.details["code"]
        .as_str()
        .is_some_and(|code| yi_tools::shell_cell(code).is_some());
    if tool == "ipython" && !output.is_error && !shell && text.chars().count() > LARGE_PRINT_CHARS {
        holds.push(yi_types::graph::LARGE_PRINT.to_owned());
    }
    holds
}

/// Invariant: a command a call arms runs later on the host with no sandbox and no container,
/// so it passes every gate bash does, and a containment the sandbox would enforce is refused.
async fn gate_armed(
    command: &str,
    (rules, wall, broker): Gates<'_>,
    walled: (&[PathBuf], &[PathBuf]),
    context: &ToolContext,
) -> Option<String> {
    let rules = rules
        .as_deref()
        .map(|rules| (rules, RuleEngine::check_tool as RuleScan));
    let refused = host_wall(command, rules, walls_of(broker, wall, walled), &context.cwd);
    if refused.is_some() {
        return refused;
    }
    let broker = broker.map(Arc::clone);
    let (id, owned) = (context.call_id.clone(), command.to_owned());
    let container = context.container.is_some();
    tokio::task::spawn_blocking(move || refuse_armed(&owned, container, broker.as_deref(), &id))
        .await
        .unwrap_or_else(|join_error| Some(format!("permission check failed: {join_error}")))
}

pub(crate) type RuleScan = fn(&RuleEngine, &str, &str) -> Option<String>;

/// The gate of a heartbeat's `exec://` source and a spawn's `check`: each runs later on the host,
/// so it meets what an armed todo command does. Spares are read per call: a store attaches late.
pub(crate) fn host_gate(
    wiring: &crate::wiring::RuntimeWiring,
    rules: Arc<dyn Fn() -> Option<Arc<RuleEngine>> + Send + Sync>,
    scan: RuleScan,
    own: Option<crate::wiring::OwnPathsFn>,
) -> Arc<crate::schedule::GateFn> {
    let (broker, contained) = (wiring.broker.clone(), wiring.wall.container.is_some());
    let (wall, cwd) = (wiring.wall.clone(), wiring.cwd.clone());
    let roots = walled_roots(&wall, broker.as_deref());
    Arc::new(move |command: &str| {
        let spared: Vec<PathBuf> = own.iter().flat_map(|own| own(None)).collect();
        let rules = rules();
        let rules = rules.as_deref().map(|rules| (rules, scan));
        let wall = wall.clone().everywhere(None);
        let walls = walls_of(broker.as_ref(), &wall, (&roots, &spared));
        host_wall(command, rules, walls, &cwd).or_else(|| {
            let asking = crate::kernel::client::asking_id();
            refuse_armed(command, contained, broker.as_deref(), &asking)
        })
    })
}

/// A holder's wall beside its walled roots and spares; `None` under yolo, which no wall binds.
type Walls<'a> = Option<(&'a crate::wall::Wall, (&'a [PathBuf], &'a [PathBuf]))>;

fn walls_of<'a>(
    broker: Option<&Arc<PermissionBroker>>,
    wall: &'a crate::wall::Wall,
    walled: (&'a [PathBuf], &'a [PathBuf]),
) -> Walls<'a> {
    let yolo = broker.is_some_and(|broker| broker.mode() == crate::PermissionMode::Yolo);
    (!yolo).then_some((wall, walled))
}

/// Invariant: a command run on the host meets the user's gate rules in every mode, then the wall
/// by its text alone: the wall's own lists, and its walled roots save a spare (#1001).
fn host_wall(
    command: &str,
    rules: Option<(&RuleEngine, RuleScan)>,
    walls: Walls<'_>,
    cwd: &std::path::Path,
) -> Option<String> {
    let args = bash(command);
    let json = serde_json::to_string(&args).unwrap_or_default();
    if let Some(refused) = rules.and_then(|(rules, scan)| scan(rules, "bash", &json)) {
        return Some(refused);
    }
    let (wall, (roots, spared)) = walls?;
    wall.check("bash", yi_tools::ToolKind::Exec, &args, cwd)
        .or_else(|| walled_root_refusal(command, roots, spared, cwd))
}

/// Refuses a command naming a root or a dir above one, but a spare, in most spellings (`~`, a glob,
/// `..` after a `cd`, glued to a flag). Text only: `$(…)`, a variable or a built path pass it.
fn walled_root_refusal(
    command: &str,
    roots: &[PathBuf],
    spared: &[PathBuf],
    cwd: &std::path::Path,
) -> Option<String> {
    if roots.is_empty() {
        return None;
    }
    let judged = yi_permission::judge_command_paths(command, cwd, |paths| {
        roots.iter().find(|root| {
            paths.iter().any(|path| {
                yi_tools::walled(std::slice::from_ref(path), root)
                    || yi_tools::walled(std::slice::from_ref(*root), path)
                        && !yi_tools::walled(spared, path)
            })
        })
    });
    match judged {
        Ok(hit) => hit.map(|root| crate::gate::outside_sandbox_refusal(root)),
        Err(why) => Some(crate::gate::walled_host_refusal(&why)),
    }
}

fn bash(command: &str) -> Map<String, Value> {
    [("command".to_owned(), Value::from(command))]
        .into_iter()
        .collect()
}

/// Blocking, since an ask waits for its answer; the kernel's `rlm_heartbeat.create` shares it.
pub fn refuse_armed(
    command: &str,
    in_container: bool,
    broker: Option<&PermissionBroker>,
    call_id: &str,
) -> Option<String> {
    if in_container {
        return Some(format!(
            "`{command}` runs later on the host, and this session's commands run in a container"
        ));
    }
    let held = |broker: &PermissionBroker| broker.is_noclip() && broker.contains();
    if broker.is_some_and(|broker| broker.confines_walled() || held(broker)) {
        return Some(crate::gate::walled_host_refusal(
            "it runs later on the host",
        ));
    }
    let outcome = broker?.decide_client_call(
        "bash",
        yi_tools::ToolKind::Exec,
        true,
        call_id,
        &bash(command),
        Some(command),
    );
    (!outcome.allowed).then(|| format!("Permission denied: {}", outcome.reason))
}

type Gates<'a> = (
    &'a Option<Arc<RuleEngine>>,
    &'a crate::wall::Wall,
    Option<&'a Arc<PermissionBroker>>,
);

/// The §7.3 tee target: the home root, never the user's working tree; one dir per session.
pub(crate) fn default_spill_root() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".yi").join(yi_tools::SPILLS))
}

/// Every session store: `~/.yi/sessions` and the `--session-dir` in use, which the broker holds
/// as host-owned (D335).
pub(crate) fn session_stores(broker: Option<&PermissionBroker>) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".yi/sessions"));
    let held = broker
        .map(PermissionBroker::session_stores)
        .unwrap_or_default();
    let mut stores: Vec<PathBuf> = home.into_iter().chain(held.iter().cloned()).collect();
    stores.sort();
    stores.dedup();
    stores
}

/// The spill roots and every session store: what a walled session's tools and kernel read only
/// where a later rule spares it.
pub(crate) fn spill_roots_and_stores(
    spill_root: Option<&std::path::Path>,
    broker: Option<&PermissionBroker>,
) -> Vec<PathBuf> {
    let flat =
        (spill_root.and_then(std::path::Path::parent)).map(|yi| yi.join(yi_tools::FLAT_SPILLS));
    (spill_root.map(std::path::Path::to_path_buf).into_iter())
        .chain(flat)
        .chain(session_stores(broker))
        .collect()
}

/// Invariant: a walled session reads only its family's spills and its own transcript: the spill
/// roots and session stores are walled, the board's spill dir and the transcript spared.
pub(crate) fn walled_roots(
    wall: &crate::wall::Wall,
    broker: Option<&PermissionBroker>,
) -> Vec<PathBuf> {
    if wall.is_empty() {
        return Vec::new();
    }
    spill_roots_and_stores(default_spill_root().as_deref(), broker)
}

/// Invariant: a spare, a kernel's or a tool's, never reopens a path the wall's own `deny_read`
/// covers (#1000, #1001).
pub(crate) fn unwalled(wall: &crate::wall::Wall, dir: &std::path::Path) -> bool {
    !yi_tools::walled(&wall.deny_read, dir)
}

impl ToolAdapter {
    pub fn new(
        tool: Arc<dyn Tool>,
        cwd: PathBuf,
        cancelled: CancelFlag,
        permission: Option<Arc<PermissionBroker>>,
    ) -> Self {
        Self {
            tool,
            cwd,
            cancelled,
            permission,
            spills: None,
            selector: None,
            transcript: None,
            auto_background: None,
            rules: None,
            wall: crate::wall::Wall::default(),
            ext: None,
            job_owner: None,
            task_sink: None,
            waits: false,
            rejections: std::sync::Mutex::new(std::collections::BTreeMap::new()),
            notices: std::sync::Mutex::new(std::collections::BTreeSet::new()),
            secret: crate::secret::BrokerSlot::default(),
            handoff: None,
            nudge: None,
        }
    }
}

impl AgentTool for ToolAdapter {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: self.tool.name().to_owned(),
            description: self.tool.description().to_owned(),
            parameters: self.tool.table_schema(),
            freeform: self.tool.freeform(),
        }
    }

    fn name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed(self.tool.name())
    }

    /// Only read-kind calls overlap; a mutation keeps the transcript's order.
    fn execution_mode(&self, args: &Map<String, Value>) -> yi_loop::config::ExecutionMode {
        match self.tool.kind_for(args) {
            yi_tools::ToolKind::Read => yi_loop::config::ExecutionMode::Parallel,
            yi_tools::ToolKind::Write | yi_tools::ToolKind::Exec | yi_tools::ToolKind::Ledger => {
                yi_loop::config::ExecutionMode::Sequential
            }
        }
    }

    fn runs_after_failure(&self, args: &Map<String, Value>) -> bool {
        let read = yi_tools::ToolKind::Read;
        (self.tool.kind() == read && self.tool.kind_for(args) == read)
            && !self.tool.rests_on_earlier()
            && !self.tool.user_program()
    }

    fn gates_message(&self, args: &Map<String, Value>) -> bool {
        match self.tool.kind_for(args) {
            yi_tools::ToolKind::Write | yi_tools::ToolKind::Exec => true,
            yi_tools::ToolKind::Read | yi_tools::ToolKind::Ledger => false,
        }
    }

    fn validate(&self, args: &Map<String, Value>) -> Result<(), String> {
        let args = &unsent_empties(&self.tool.schema(), args.clone());
        let Err(reason) = self.tool.validate(args) else {
            return Ok(());
        };
        let repeated = self
            .rejections
            .lock()
            .map(|mut seen| {
                let count = seen.entry(reason.clone()).or_insert(0);
                *count = count.saturating_add(1);
                *count > 1
            })
            .unwrap_or(false);
        let schema = self.tool.table_schema();
        // Incident: a template that fills no required key is the refused call itself; a todo
        // session was shown its own failing `{"evidence": …}` as the next call and sent it again.
        let fills = (schema.get("required").and_then(Value::as_array)).is_some_and(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .any(|key| !args.contains_key(key))
        });
        let address = crate::tools::is_deferred(self.tool.name())
            .then(|| format!("read(\"yi://tools/{}/schema\")", self.tool.name()));
        let named = |reason: String| match address {
            Some(address) => format!("{reason}\n{address}"),
            None => reason,
        };
        if !repeated || !fills || reason.contains("looks like {") {
            return Err(named(reason));
        }
        Err(named(format!(
            "{reason}\n{}",
            crate::affordance::call_template(self.tool.name(), &schema, args)
        )))
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        let ran = self.run(tool_call_id, args, false);
        Box::pin(async move { self.mask_outcome(ran.await.0).await })
    }

    fn execute_program<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> yi_loop::ProgramFuture<'a> {
        let ran = self.run(tool_call_id, args, true);
        Box::pin(async move {
            let (outcome, value) = ran.await;
            (self.mask_outcome(outcome).await, value)
        })
    }
}

/// Noclip's one gate on where a contained session's file tool writes: the tool runs on this machine.
fn outside_container(
    name: &str,
    args: &Map<String, Value>,
    cwd: &std::path::Path,
) -> Option<String> {
    let folder = yi_permission::resolve_links(cwd);
    let targets = crate::permission::extract_targets(name, args, cwd);
    let outside = (targets.iter())
        .find(|target| !yi_permission::resolve_links(target).starts_with(&folder))?;
    Some(format!(
        "{} is outside the folder this session shares with its container; name a path under {}",
        outside.display(),
        cwd.display()
    ))
}

impl ToolAdapter {
    /// One body for both callers, so a program's call meets every gate a model's call does.
    fn run<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        program: bool,
    ) -> yi_loop::ProgramFuture<'a> {
        let tool = Arc::clone(&self.tool);
        let mut args = unsent_empties(&tool.schema(), args);
        let wall = self.wall.clone().everywhere(None);
        let walled_roots = walled_roots(&wall, self.permission.as_deref());
        let spills = self.spills.clone();
        let store = (self.transcript.as_ref()).and_then(|store| store());
        let (selector, ledger, spills_dir) =
            (self.selector.clone(), store.clone(), self.spills.clone());
        let (session_id, transcript) = store.map_or((None, None), |store| {
            let session = yi_session::lock_session(&store);
            let id = Some(session.metadata().id.clone());
            (id, session.file_path().cloned())
        });
        let spared: Vec<PathBuf> = (spills.iter().chain(&transcript))
            .filter(|dir| !walled_roots.is_empty() && unwalled(&wall, dir))
            .cloned()
            .collect();
        let mut context = ToolContext {
            spawn: None,
            cwd: self.cwd.clone(),
            cancelled: Arc::clone(&self.cancelled),
            recovery_dir: spills,
            transcript,
            auto_background: self.auto_background,
            sandbox: None,
            deny_read: [wall.deny_read.as_slice(), &walled_roots].concat(),
            deny_write: wall.deny_write.clone(),
            container: wall.container.clone(),
            call_id: tool_call_id.to_owned(),
            job_owner: self.job_owner,
            task_sink: self.task_sink.clone(),
            waits: self.waits,
            program,
            fuse: yi_tools::Fuse::PROGRAM,
            hold_opens: None,
        };
        let permission = self.permission.clone();
        let rules = self.rules.clone();
        let ext = self.ext.clone();
        let handoff = self.handoff.clone();
        let call_id = tool_call_id.to_owned();
        Box::pin(async move {
            // Incident: a cell's interrupt never reached a lent call, which held the kernel for
            // the client's whole wait; only the model's turn, which cancel stops, calls one.
            if context.program && tool.lent() {
                let why = format!(
                    "{} is a tool a client lent the session, so only the model calls it: a cell's interrupt could not release the client's call",
                    tool.name()
                );
                let result = yi_loop::tool::error_tool_result_kind(
                    &why,
                    yi_types::event::ToolErrorKind::Denied,
                );
                return (
                    ToolOutcome {
                        result,
                        is_error: true,
                    },
                    None,
                );
            }
            let refuse = |result: yi_types::event::ToolResult| {
                let outcome = ToolOutcome {
                    result,
                    is_error: true,
                };
                (outcome, None)
            };
            let denied = |reason: &str| {
                yi_loop::tool::error_tool_result_kind(
                    reason,
                    yi_types::event::ToolErrorKind::Denied,
                )
            };
            if let Some(ext) = &ext {
                ext(crate::ext::Event::ToolCall {
                    name: tool.name().to_owned(),
                    target: args
                        .get("path")
                        .and_then(Value::as_str)
                        .map(|path| yi_permission::resolve_target(path, &context.cwd)),
                });
            }
            if let Some(rules) = &rules {
                if let Some(path) = args.get("path").and_then(Value::as_str) {
                    crate::harness::arm_target(
                        &self.cwd,
                        &yi_permission::resolve_target(path, &self.cwd),
                        rules,
                    );
                }
                crate::harness::compile(&self.cwd, rules);
            }
            if tool.name() == "ask_user" {
                crate::harness::note_ask(&self.cwd);
            }
            if let Some(denial) = crate::harness::denial(&self.cwd, tool.name(), &args) {
                return refuse(denied(&denial));
            }
            // User rules gate before permission: a matching gate rule denies with its body.
            let gate_span = yi_types::trace::span("tool.gate").arg("tool", tool.name());
            let args_json = serde_json::to_string(&args).unwrap_or_default();
            if let Some(rules) = &rules
                && let Some(denial) = rules.check_tool(tool.name(), &args_json)
            {
                return refuse(yi_loop::tool::error_tool_result_kind(
                    &denial,
                    yi_types::event::ToolErrorKind::Denied,
                ));
            }
            let call_kind = tool.kind_for(&args);
            let kind = match call_kind {
                yi_tools::ToolKind::Write => yi_tools::ToolKind::Write,
                _ => tool.kind(),
            };
            let call_irreversible = tool.irreversible(&args);
            let row = match (tool.lent(), tool.user_program()) {
                (true, _) => "lent:*",
                (false, true) => "exec:*",
                (false, false) => tool.name(),
            };
            let lift = crate::wall::table::LAUNCHED;
            let contained = permission
                .as_deref()
                .is_some_and(PermissionBroker::contains);
            let scoped = (permission.as_deref()).is_some_and(PermissionBroker::holds_scope);
            let network = yi_tools::Sandbox::confines_network();
            let noclip = (permission.as_deref()).is_some_and(PermissionBroker::is_noclip);
            let walls_apply = permission
                .as_deref()
                .is_none_or(|broker| broker.mode() != crate::PermissionMode::Yolo);
            if let Some(denial) = walls_apply
                .then(|| {
                    (wall.table.gate(row, tool.name(), &wall, lift))
                        .or_else(|| {
                            wall.table
                                .unconfined(row, (&wall, contained, network), lift)
                        })
                        .or_else(|| {
                            (wall.table)
                                .scope_unconfined(row, contained)
                                .filter(|_| scoped)
                        })
                        .or_else(|| wall.check(tool.name(), kind, &args, &context.cwd))
                        .or_else(|| {
                            (noclip
                                && wall.container.is_some()
                                && kind == yi_tools::ToolKind::Write)
                                .then(|| outside_container(tool.name(), &args, &context.cwd))?
                        })
                })
                .flatten()
            {
                return refuse(yi_loop::tool::error_tool_result_kind(
                    &denial,
                    yi_types::event::ToolErrorKind::Denied,
                ));
            }
            drop(gate_span);
            for command in tool.arms(&args) {
                let walled = (walled_roots.as_slice(), spared.as_slice());
                let gates = (&rules, &wall, permission.as_ref());
                let refused = gate_armed(&command, gates, walled, &context).await;
                if let Some(denial) = refused {
                    return refuse(yi_loop::tool::error_tool_result_kind(
                        &denial,
                        yi_types::event::ToolErrorKind::Denied,
                    ));
                }
            }
            if crate::handoff::asked(tool.name(), &args) {
                let session = session_id.clone().unwrap_or_default();
                let handed = tokio::task::spawn_blocking(move || {
                    crate::handoff::hand(handoff.as_deref(), &args, &context, session)
                });
                let output = handed.await.unwrap_or_else(|error| {
                    yi_tools::error_output(format!("hand-off failed: {error}"))
                });
                let is_error = output.is_error;
                return (
                    ToolOutcome {
                        result: output.result,
                        is_error,
                    },
                    None,
                );
            }
            let (mut contained, mut outside): (Option<Arc<PermissionBroker>>, _) = (None, None);
            if let Some(broker) = permission.as_ref() {
                let reporter = Arc::clone(broker);
                let gate_broker = Arc::clone(broker);
                let gate_tool = Arc::clone(&tool);
                let gate_args = args.clone();
                let gate_cwd = context.cwd.clone();
                let gate_call_id = call_id.clone();
                let outcome = tokio::task::spawn_blocking(move || {
                    let span = yi_types::trace::span("tool.preview").arg("tool", gate_tool.name());
                    let preview = gate_tool.preview(&gate_args, &gate_cwd);
                    drop(span);
                    let _span = yi_types::trace::span("tool.decide").arg("tool", gate_tool.name());
                    let (name, kind) = (gate_tool.name(), call_kind);
                    let irreversible = call_irreversible;
                    let lent = gate_tool.lent();
                    let call = (name, kind, irreversible, gate_call_id.as_str(), lent);
                    gate_broker.judge_call(call, &gate_args, preview.as_deref())
                })
                .await;
                match outcome {
                    Ok(outcome) if outcome.allowed => {
                        if let Containment::Contained { widen, .. } = &outcome.containment {
                            let built = reporter.sandbox_for(&context.cwd, &wall, widen.as_slice());
                            context.sandbox = match built {
                                Ok(built) => built.map(|mut sandbox| {
                                    sandbox.deny_read.extend_from_slice(&walled_roots);
                                    sandbox.spared.clone_from(&spared);
                                    sandbox
                                }),
                                Err(why) => return refuse(denied(&why)),
                            };
                            context.spawn =
                                Some(reporter.spawn_hook(wall.clone(), context.cwd.clone()));
                            outside = reporter.outside_notice(tool.name(), &args, &outcome);
                            contained = context.sandbox.as_ref().map(|_| reporter);
                        } else if wall.container.is_none() {
                            outside = reporter.outside_notice(tool.name(), &args, &outcome);
                        }
                    }
                    Ok(outcome) => {
                        return refuse(yi_loop::tool::error_tool_result_kind(
                            &format!("Permission denied: {}", outcome.reason),
                            yi_types::event::ToolErrorKind::Denied,
                        ));
                    }
                    Err(join_error) => {
                        return refuse(error_tool_result(&format!(
                            "permission check failed: {join_error}"
                        )));
                    }
                }
            }
            let name = tool.name().to_owned();
            let command = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let guide = (args.get("path").and_then(Value::as_str))
                .is_some_and(|path| path.starts_with("yi://"));
            // On the host, or in the secrets broker's own sandbox, the command text is the only wall left (#1001).
            let on_host = crate::secret::has_placeholder(&command)
                || context.sandbox.is_none() && context.container.is_none();
            if let Some(denial) = (walls_apply && on_host)
                .then(|| walled_root_refusal(&command, &walled_roots, &spared, &context.cwd))
                .flatten()
            {
                return refuse(yi_loop::tool::error_tool_result_kind(
                    &denial,
                    yi_types::event::ToolErrorKind::Denied,
                ));
            }
            if tool.name() == "bash"
                && let Some(result) = self
                    .handle_secret_bash(&mut args, &command, &context.cwd)
                    .await
            {
                return result;
            }
            let cwd = context.cwd.clone();
            let targets = crate::permission::extract_targets(&name, &args, &cwd);
            let mutating = !matches!(kind, yi_tools::ToolKind::Read | yi_tools::ToolKind::Ledger);
            let output = tokio::task::spawn_blocking(move || {
                let _span = yi_types::trace::span("tool.execute").arg("tool", tool.name());
                tool.execute(args, &context)
            })
            .await;
            if mutating && let Some(store) = ledger.as_ref() {
                crate::checkpoint::note_mutating_call(&cwd, tool_call_id, store.clone());
            }
            match output {
                Ok(mut output) => {
                    let _after = yi_types::trace::span("tool.after").arg("tool", name.as_str());
                    let value = output.value.take();
                    // A contained command the sandbox refused asks the next time, rather than failing the same way forever.
                    // One at or naming a path under the own walls is never kept: Seatbelt judges
                    // each run, so a retry neither asks to leave nor claims the own transcript.
                    let own = |path: &std::path::Path| yi_tools::walled(&walled_roots, path);
                    let named = (command.split_whitespace())
                        .any(|word| own(&yi_permission::resolve_target(word, &cwd)));
                    if let Some(broker) = &contained
                        && let Some(refusal) = (output.result.details.get("sandboxRefusal"))
                            .and_then(yi_tools::SandboxRefusal::from_json)
                        && !named
                        && !matches!(&refusal, yi_tools::SandboxRefusal::Path(path) if own(path))
                        && let Some(notice) = broker.note_containment_failure(refusal)
                    {
                        let mut replaced = false;
                        for block in &mut output.result.content {
                            if let yi_types::message::Content::Text { text, .. } = block
                                && text.starts_with("next: the sandbox refused")
                            {
                                *text = notice.clone();
                                replaced = true;
                            }
                        }
                        if !replaced {
                            output
                                .result
                                .content
                                .push(yi_types::message::Content::Text {
                                    text: notice,
                                    text_signature: None,
                                });
                        }
                    }
                    verdict_is_a_result(&mut output);
                    if let (Some(store), Some(usage)) = (&ledger, &output.result.usage) {
                        crate::spend::append_main_usage(
                            store,
                            format!("{}{name}", crate::spend::TOOL_USAGE_PREFIX),
                            usage.clone(),
                            Some(output.result.details.clone()),
                        )
                        .ok();
                    }
                    if let (Some(selector), Some(spills)) = (
                        selector.as_deref().filter(|_| name == "bash" && !program),
                        &spills_dir,
                    ) {
                        crate::select::widen(
                            selector,
                            ledger,
                            spills,
                            &command,
                            &mut output.result,
                        )
                        .await;
                    }
                    if name == "bash"
                        && let Some(source) = external_source(&command, &output.result.details)
                    {
                        for block in &mut output.result.content {
                            if let yi_types::message::Content::Text { text, .. } = block {
                                *text = crate::fetch::fence_untrusted(&source, text, None);
                            }
                        }
                    }
                    let mut holds = facts_of(&name, &output);
                    if !output.is_error
                        && !guide
                        && rules.as_ref().is_some_and(|rules| rules.third_call(&name))
                    {
                        holds.push(yi_types::graph::REPEATED_CALLS.to_owned());
                    }
                    let facts = crate::affordance::Facts {
                        holds: &holds.iter().map(String::as_str).collect::<Vec<_>>(),
                        name: "",
                        cap: crate::affordance::TOOL_LINES,
                    };
                    for line in
                        crate::affordance::render(crate::affordance::shipped(), &name, &facts)
                            .into_iter()
                            .chain(outside)
                    {
                        crate::affordance::append(&mut output.result, &line);
                    }
                    if mutating {
                        let rows = [
                            crate::checkpoint::take_snapshots_off_row(&cwd),
                            crate::checkpoint::take_fault_row(&cwd),
                        ];
                        for row in rows.iter().flatten() {
                            crate::affordance::append(&mut output.result, row);
                        }
                    }
                    if kind == yi_tools::ToolKind::Write && !output.is_error {
                        for row in targets
                            .iter()
                            .filter_map(|file| crate::draft::unsaved_row(file))
                        {
                            crate::affordance::append(&mut output.result, &row);
                        }
                    }
                    if (name == "edit" || name == "write") && !output.is_error {
                        crate::harness::note_edit(&self.cwd);
                    }
                    if name == "bash" {
                        let exit_ok = output
                            .result
                            .details
                            .get("exitCode")
                            .and_then(Value::as_i64)
                            .is_none_or(|code| code == 0);
                        crate::harness::note_gate(&self.cwd, &command, !output.is_error && exit_ok);
                    }
                    if let Some(row) = self.second_look(&name, &args_json, &output) {
                        crate::affordance::append(&mut output.result, &row);
                    }
                    if name == "bash"
                        && let Ok(mut seen) = self.notices.lock()
                    {
                        for notice in crate::affordance::command_notices(&command) {
                            if seen.insert(notice) {
                                crate::affordance::append(&mut output.result, notice);
                            }
                        }
                    }
                    let text = result_text(&output.result);
                    if let Some(rules) = &rules {
                        let failed =
                            yi_types::event::shown_failed(output.is_error, &output.result.details);
                        rules.check_result(&name, &args_json, &text, failed);
                    }
                    if let Some(ext) = &ext {
                        ext(crate::ext::Event::ToolResult {
                            files_matched: files_matched(&name, &output.result),
                            exit: output
                                .result
                                .details
                                .get("exitCode")
                                .and_then(Value::as_i64)
                                .and_then(|code| i32::try_from(code).ok())
                                .or(Some(i32::from(output.is_error))),
                            check: name == "bash" && crate::ext::orchestrate::is_check(&command),
                            name,
                        });
                    }
                    (
                        ToolOutcome {
                            result: output.result,
                            is_error: output.is_error,
                        },
                        value,
                    )
                }
                Err(join_error) => {
                    let result = error_tool_result(&format!("tool execution failed: {join_error}"));
                    (
                        ToolOutcome {
                            result,
                            is_error: true,
                        },
                        None,
                    )
                }
            }
        })
    }
}

mod options;
mod secret;
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn large_print(tool: &str, chars: usize, code: &str, is_error: bool) -> bool {
        let mut output = yi_tools::text_output("é".repeat(chars));
        output.result.details = serde_json::json!({ "code": code });
        output.is_error = is_error;
        super::facts_of(tool, &output).contains(&yi_types::graph::LARGE_PRINT.to_owned())
    }

    #[test]
    fn only_a_large_successful_python_result_is_a_large_print() {
        let limit = super::LARGE_PRINT_CHARS;
        assert!(large_print("ipython", limit + 1, "print(x)", false));
        assert!(!large_print("ipython", limit, "print(x)", false));
        assert!(!large_print("bash", limit + 1, "print(x)", false));
        assert!(!large_print("ipython", limit + 1, "f()", true));
        assert!(!large_print(
            "ipython",
            limit + 1,
            "%%bash\ncargo test",
            false
        ));
        assert!(!large_print("ipython", limit + 1, "!cargo test", false));
    }

    #[test]
    fn yolo_keeps_the_hand_off_parameter() {
        let cwd = std::env::temp_dir();
        let broker = std::sync::Arc::new(crate::PermissionBroker::new(
            crate::PermissionMode::Yolo,
            cwd.clone(),
            Vec::new(),
            None,
            tokio::sync::broadcast::channel(8).0,
        ));
        let cancelled: yi_tools::CancelFlag = std::sync::Arc::new(|| false);
        let adapter = super::ToolAdapter::new(
            std::sync::Arc::new(yi_tools::BashTool::default()),
            cwd,
            cancelled,
            Some(broker),
        );
        let definition = <super::ToolAdapter as yi_loop::AgentTool>::definition(&adapter);
        assert!(
            definition
                .parameters
                .pointer("/properties/handoff")
                .is_some(),
            "a yolo session must still offer the user-only hand-off"
        );
    }

    #[tokio::test]
    async fn yolo_hands_off_instead_of_running_plain_bash() {
        let cwd = std::env::temp_dir();
        let broker = std::sync::Arc::new(crate::PermissionBroker::new(
            crate::PermissionMode::Yolo,
            cwd.clone(),
            Vec::new(),
            None,
            tokio::sync::broadcast::channel(8).0,
        ));
        let cancelled: yi_tools::CancelFlag = std::sync::Arc::new(|| false);
        let adapter = super::ToolAdapter::new(
            std::sync::Arc::new(yi_tools::BashTool::default()),
            cwd,
            cancelled,
            Some(broker),
        );
        let args = serde_json::json!({"command": "echo ran", "handoff": true});
        let args = args.as_object().cloned().unwrap_or_default();
        let signal = yi_loop::interrupt::InterruptSignal::default();
        let outcome = yi_loop::AgentTool::execute(&adapter, "c1", args, &signal).await;
        let said = yi_types::message::join_text(&outcome.result.content, "\n");
        assert!(
            outcome.is_error,
            "the command ran instead of being handed off: {said}"
        );
        assert!(said.contains("Not handed off"), "{said}");
    }

    #[test]
    fn a_flag_after_cd_still_scopes_the_relative_paths_that_follow() {
        let roots = [PathBuf::from("/home/u/.yi/sessions")];
        let refused = |command: &str| {
            super::walled_root_refusal(command, &roots, &[], Path::new("/work")).is_some()
        };
        assert!(refused("cd '/home/u/.yi/other' && cat ../sessions/x.jsonl"));
        assert!(refused(
            "cd -- '/home/u/.yi/other' && cat ../sessions/x.jsonl"
        ));
        assert!(refused(
            "cd -P /home/u/.yi/other && cat ../sessions/x.jsonl"
        ));
        assert!(!refused("cd -- /home/u/.yi/other && cat notes.txt"));
    }

    #[test]
    fn a_quoted_or_escaped_space_keeps_a_walled_path_whole() {
        let roots = [PathBuf::from("/home/u/my store")];
        let refused = |command: &str| {
            super::walled_root_refusal(command, &roots, &[], Path::new("/work")).is_some()
        };
        assert!(refused("cat '/home/u/my store/x'"));
        assert!(refused("cat \"/home/u/my store\"/x"));
        assert!(refused("cat /home/u/my\\ store/x"));
        assert!(!refused("cat '/home/u/my notes/x'"));
    }

    /// Incident: a polled background job printed the app's words with no command for the fence to
    /// read, so the shell tool marks the job and the fence follows the mark.
    #[test]
    fn a_polled_job_the_shell_tool_marked_is_fenced_as_its_source() {
        let marked =
            serde_json::json!({ "job": 3, "exitCode": 0, "externalSource": "agent-desktop" });
        assert_eq!(
            super::external_source("", &marked).as_deref(),
            Some("agent-desktop")
        );
        assert_eq!(
            super::external_source("agent-desktop status", &serde_json::json!({})).as_deref(),
            Some("agent-desktop")
        );
        assert!(
            super::external_source(
                "ls ~/.yi/plugins/agent-desktop",
                &serde_json::json!({ "job": 3 })
            )
            .is_none(),
            "a command that merely names the program prints Yi's own listing"
        );
    }

    #[test]
    fn command_notices_fire_only_for_their_real_shapes() {
        assert_eq!(
            crate::affordance::command_notices("just check | tail -5").len(),
            1
        );
        assert!(
            crate::affordance::command_notices("just check | tail -5")[0].contains("last command")
        );
        assert!(
            crate::affordance::command_notices("set -o pipefail; just check | tail -5")[0]
                .contains("pipefail")
        );
        assert!(crate::affordance::command_notices("just check").is_empty());
        assert!(crate::affordance::command_notices("echo 'just check | tail -5'").is_empty());
        assert_eq!(crate::affordance::command_notices("git add -A").len(), 1);
        assert!(crate::affordance::command_notices("git add crates/").is_empty());
        assert!(crate::affordance::command_notices("grep -r ~/.yi/sessions").is_empty());
    }
    struct Stub(ToolDef);

    impl AgentTool for Stub {
        fn definition(&self) -> ToolDef {
            self.0.clone()
        }

        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _args: Map<String, Value>,
            _signal: &'a InterruptSignal,
        ) -> ToolFuture<'a> {
            Box::pin(async move {
                ToolOutcome {
                    result: error_tool_result("stub"),
                    is_error: true,
                }
            })
        }
    }

    #[test]
    fn the_index_serves_the_builder_row() -> Result<(), Box<dyn std::error::Error>> {
        let def = ToolDef {
            name: "wait".to_owned(),
            description: "First line of the guide.\nThe paragraphs below it.".to_owned(),
            parameters: Value::Object(Map::new()),
            freeform: None,
        };
        let tool: Arc<dyn AgentTool> = Arc::new(Stub(def.clone()));
        let index = SessionToolIndex::new(Arc::new(move || vec![Arc::clone(&tool)]));
        let rows = crate::fetch::ToolIndex::rows(&index);
        let served = rows.first().ok_or("one tool, one row")?;
        let built = SessionToolIndex::row(&def);
        assert_eq!(
            served.name, built.name,
            "the index serves the builder's row"
        );
        assert_eq!(served.summary, "First line of the guide.");
        assert_eq!(served.summary, built.summary);
        assert_eq!(served.whole, built.whole);
        assert!(!built.whole, "a deferred tool's entry is shape-only");
        let core = ToolDef {
            name: "read".to_owned(),
            ..def.clone()
        };
        assert!(
            SessionToolIndex::row(&core).whole,
            "a core tool's entry is whole"
        );
        Ok(())
    }
}
