#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

mod args;
mod ask;
mod ask_check;
mod catalog;
mod commands;
mod contain;
mod debug;
mod doctor;
mod early;
mod fetch;
mod host;
mod kill;
mod lanes;
mod local;
mod lsp;
mod memory;
mod models;
mod plan;
mod plugin;
mod ps;
mod roles;
mod rpc;
mod secret_cmd;
mod sessions;
mod setup;
mod stats;
mod todo;
mod tool_import;
mod trust;
mod tty;
mod update;
mod user_config;
mod watch;
mod why;
mod worker;

use std::sync::Arc;
use yi_runtime::mcp_page;
use yi_types::config::{DEFAULT_MAX_DEPTH, RlmConfig};

use args::{Args, Resume, parse_args};
use lanes::{SHUTDOWN_GRACE, claim_lane, configured_lanes, end_host, release_lane};
use user_config::{
    acp_session_kind, config, configured_auto_background, configured_roles, home, load_config,
    refreshed, reload_config,
};

use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::event::{AgentEvent, AssistantMessageEvent};
use yi_types::model::{Effort, Model};

use yi_runtime::faux::faux_model;

fn resolve(spec: &str) -> Result<Model, String> {
    let Some((provider, id)) = spec.split_once('/') else {
        return Err(format!("unknown model {spec} (use provider/id)"));
    };
    if provider == "faux" {
        return Ok(faux_model());
    }
    yi_runtime::select_model(provider, id)
}
/// A provider whose models arrive from discovery later, so a miss now is not an unknown model.
fn model_may_be_discovered(provider: &str) -> bool {
    provider == "lyber"
        || config()
            .providers
            .as_ref()
            .and_then(|providers| providers.get(provider))
            .is_some_and(|provider| provider.models.is_empty())
}

fn session_defaults(
    spec: &str,
    effort: Effort,
    mode: yi_runtime::PermissionMode,
) -> Result<Option<yi_acp::SessionDefaults>, String> {
    let defaults = |model| yi_acp::SessionDefaults {
        model,
        effort,
        mode,
    };
    match spec.split_once('/') {
        Some((provider, id)) if model_may_be_discovered(provider) => {
            Ok(yi_runtime::resolve_model(provider, id).map(defaults))
        }
        _ => resolve(spec).map(|model| Some(defaults(model))),
    }
}

fn render_text(event: &AgentEvent) -> Option<String> {
    match event {
        AgentEvent::MessageUpdate {
            assistant_message_event: AssistantMessageEvent::TextDelta { delta, .. },
            ..
        } => Some(delta.clone()),
        _ => None,
    }
}

fn effective_cwd(args: &Args) -> std::path::PathBuf {
    args.cwd.as_ref().map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        std::path::PathBuf::from,
    )
}

fn work_dir(lane: Option<std::path::PathBuf>, args: &Args) -> std::path::PathBuf {
    lane.unwrap_or_else(|| effective_cwd(args))
}

fn proxy_from_env() -> Result<Option<yi_runtime::ProxyConfig>, String> {
    yi_runtime::proxy_from_env()
}

/// Incident: the ACP builder mapped a refusal to "exit code 2" and the TUI showed the user
/// exactly that; the reason travels with the code so every surface can say it.
struct Refused {
    code: i32,
    reason: String,
    class: yi_types::telemetry::ErrorClass,
}

fn exit_refused(refused: Refused) -> i32 {
    eprintln!("error: {} [{}]", refused.reason, refused.class);
    refused.code
}

fn build_session(
    args: &Args,
    asker: Option<yi_runtime::Asker>,
    shower: Option<yi_runtime::Shower>,
    session_id: Option<&str>,
    prompts_close: bool,
    [unattended, exits_idle]: [bool; 2],
) -> Result<(AgentSession, std::sync::Arc<yi_runtime::SubagentHost>), Refused> {
    // Invariant: the first statement here, so no lever is read on both sides of the
    // override and a refused file stops the run before the session, and any model call.
    let _build = yi_types::trace::span("build_session");
    let levers = yi_types::trace::span("build_session.levers");
    yi_runtime::levers::init(args.eval).map_err(|reason| Refused {
        code: 1,
        reason,
        class: yi_types::telemetry::ErrorClass::RefusalConfig,
    })?;
    drop(levers);
    reload_config();
    let args = &refreshed(args);
    drop(yi_runtime::retention::sweep_home_hourly(home()));
    let _the_next_start_tries =
        std::thread::Builder::new().spawn(|| yi_runtime::runs::reap(home()));
    let sessions = default_session_dir(args);
    // The day's one check is the person's: a harness with its own session directory leaves it.
    let own = !unattended && sessions == home().join(".yi/sessions");
    if own && user_config::health_notices() {
        drop(yi_runtime::health::check_daily(
            home(),
            &sessions,
            env!("ARCHITECTURE_VERSION"),
        ));
    }
    yi_runtime::node::configure_from(&config());
    if args.model.is_empty() {
        return Err(Refused {
            code: 2,
            reason: "no model configured (pass --model provider/id or set \"model\" in ~/.yi/config.json)".to_owned(),
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        });
    }
    let model = resolve(&args.model).map_err(|reason| Refused {
        code: 2,
        reason,
        class: yi_types::telemetry::ErrorClass::RefusalUnknownModel,
    })?;
    // `--faux` scripts whatever model is named, which keeps its id and catalog facts on
    // screen; the host starts no request of its own below, while a scripted tool call still
    // runs (#943).
    let faux = args.faux.is_some() || model.provider == "faux";
    let interactive = {
        use std::io::IsTerminal;
        std::io::stdin().is_terminal()
    };
    // Incident: an inherited proxy value ureq cannot dial refused every faux run too, so an
    // operator's shell broke `just check`. A faux run keeps a proxy it can dial, so a request
    // that leaks rides it where a test's listener sees it (#943).
    let proxy = match proxy_from_env() {
        Ok(proxy) => proxy,
        Err(_) if faux => None,
        Err(reason) => {
            return Err(Refused {
                code: 2,
                reason,
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            });
        }
    };
    let telemetry = config()
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.enabled)
        .unwrap_or(false)
        .then(|| Arc::new(yi_runtime::Telemetry::default()));
    let provider = Arc::new(
        yi_runtime::ProviderStream::new(session_id.map(str::to_owned))
            .with_long_cache(interactive)
            .with_prompt_cache_ttl(config().prompt_cache_ttl.clone())
            .with_reasoning_controls(
                config().reasoning_summary.clone(),
                config().verbosity.clone(),
                config().output_encrypted_content.unwrap_or(false),
            )
            .with_proxy(proxy.clone())
            .with_routing(config().routing.clone())
            .with_telemetry(telemetry.clone())
            .with_forced_faux(faux),
    );
    if !faux {
        // Resolved through the session's proxy so an OAuth refresh can reach the token
        // endpoint from behind the same wall the stream rides through.
        let auth = yi_types::trace::span("build_session.auth");
        let credential = provider
            .credential(&model.provider)
            .map_err(|_| login::no_credential(&model.provider))?;
        drop(auth);
        let _span = yi_types::trace::span("build_session.catalog_refresh");
        catalog::spawn_refresh(&model.provider, Some(&credential.secret), proxy.as_ref());
    }
    if faux {
        provider.queue_faux_timed(shells::faux_replies(args).map_err(|reason| Refused {
            code: 2,
            reason,
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        })?);
    }
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model,
            thinking_level: args.thinking,
            tool_execution: yi_loop_default(),
        },
        provider,
    );
    if let Some(telemetry) = telemetry {
        session.set_telemetry(telemetry);
    }
    let cwd = effective_cwd(args);
    let home = home().to_path_buf();
    if faux {
        yi_runtime::lane::forbid_fetch();
    }
    lanes::placeable(args, &home)?;
    let claiming = yi_types::trace::span("build_session.claim_lane");
    let claimed = claim_lane(args, &home, session_id);
    drop(claiming);
    let (lane, pool) = match claimed {
        Ok(claimed) => claimed,
        Err(message) => {
            return Err(Refused {
                code: 1,
                reason: match message == lanes::FIRST_COMMIT {
                    true => message,
                    false => format!("lane: {message}"),
                },
                class: yi_types::telemetry::ErrorClass::RefusalLane,
            });
        }
    };
    let work = work_dir(lane.as_ref().map(|lane| lane.path().to_path_buf()), args);
    let settings = config();
    let configured = (settings.permissions.as_ref()).and_then(|p| p.allow.clone());
    let rules = args.allow_rules(&configured.unwrap_or_default())?;
    args.launch_name()?;
    if let Some(tokens) = args.tokens {
        session.set_token_lease(yi_types::plan::doc::TokenBudget(tokens));
        session.charge_token_lease(args.reopen.spent);
    }
    let mut wall = args.wall(&cwd, &work)?;
    let container = lanes::contain(args, lane.as_ref(), &mut wall)?;
    let broker = std::sync::Arc::new(
        yi_runtime::PermissionBroker::new(
            args.mode,
            work.clone(),
            rules,
            asker,
            session.events_sender(),
        )
        .with_sandbox(match args.mode {
            yi_runtime::PermissionMode::Yolo => None,
            _ => yi_runtime::workspace_sandbox(&work, &home, None),
        })
        .with_wall(&wall)
        .with_session_store(&default_session_dir(args))
        .with_unattended(unattended)
        .with_egress(
            (settings.sandbox.clone())
                .and_then(|sandbox| sandbox.egress)
                .unwrap_or_default(),
        )
        .with_host_recipes(
            (settings.sandbox.clone())
                .and_then(|sandbox| sandbox.host_recipes)
                .unwrap_or_default(),
        ),
    );
    let configured = (settings.permissions.as_ref()).and_then(|p| p.allow_write.as_deref());
    for dir in args
        .allow_write
        .iter()
        .chain(configured.into_iter().flatten())
    {
        broker
            .grant_write(&cwd.join(dir))
            .map_err(|reason| Refused {
                code: 2,
                reason: format!("allow-write: {reason}"),
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            })?;
    }
    args.grant_scope(&broker, &cwd, &work)?;
    if prompts_close {
        broker.prompts_close_on_settle();
    }
    shells::mail_starts_daemon(args);
    yi_runtime::post::configure(config().mail.as_ref().and_then(|mail| mail.hop_limit));
    let tools_home = home.clone();
    let extensions = yi_types::trace::span("build_session.install_extensions");
    let mut host = shells::session_extensions(args, &work, session.model().context_window);
    if unattended {
        let slot = yi_runtime::ext::Slot::new(yi_runtime::ext::Rank::Mode, "unattended");
        host.attach(slot, yi_runtime::unattended_fragment().to_owned());
    }
    session.install_extensions(host);
    drop(extensions);
    let provider = std::sync::Arc::clone(session_provider(&session));
    let freeform_grammar = config()
        .edit
        .as_ref()
        .and_then(|edit| edit.freeform_grammar)
        .unwrap_or(false);
    let selector = roles::selector_model()
        .map(|model| yi_runtime::select::Selector::new(std::sync::Arc::clone(&provider), model));
    session.set_selector(selector);
    session.set_rewriter(roles::rewriter(&provider, &work, &home));
    session.set_suggester(roles::suggester(&provider));
    let recap = config().recap.as_ref().and_then(|recap| recap.auto);
    session.set_auto_recap(recap.unwrap_or(true));
    session.set_shower(shower);
    (session.trial_slot()).set_source(shells::yi_source());
    let search = roles::web_search_provider(proxy.clone()).map_err(|reason| Refused {
        code: 2,
        reason,
        class: yi_types::telemetry::ErrorClass::RefusalConfig,
    })?;
    provider.set_web_search(search);
    let wiring = yi_types::trace::span("build_session.attach_runtime");
    let host = yi_runtime::attach_runtime(
        &mut session,
        yi_runtime::RuntimeWiring {
            provider,
            system_prompt: String::new(),
            tool_execution: yi_loop_default(),
            cwd: work.clone(),
            home: home.clone(),
            lane_slots: lanes::lane_slots(),
            mcp_read: Some(std::sync::Arc::new(McpOneShot)),
            broker: Some(broker),
            tools: std::sync::Arc::new(move || {
                yi_runtime::session_tools(
                    freeform_grammar,
                    Some(yi_runtime::documents(&tools_home)),
                    Some(tools_home.join(".yi/tools")),
                )
            }),
            lsp: config().lsp.clone(),
            depth: 0,
            max_depth: config()
                .rlm
                .as_ref()
                .map_or(DEFAULT_MAX_DEPTH, RlmConfig::depth),
            rlm_dir: default_session_dir(args).join(format!("rlm-{}", std::process::id())),
            family_dir: session_id.map(|id| sessions::board_dir(&default_session_dir(args), id)),
            sessions_dir: Some(default_session_dir(args)),
            summarizer: roles::summarizer_model(args),
            advisor: Some(roles::advisor()),
            parent_link: None,
            wall,
            plan_stale_turns: config()
                .plan
                .as_ref()
                .and_then(|plan| plan.stale_reminder_turns),
            plans_dir: configured_plans_dir(&work),
            auto_background: configured_auto_background(exits_idle),
            exits_idle,
            deadline: args.deadline.map(std::time::Duration::from_secs),
            // A cold venv installs from PyPI; a scripted run boots it at its first cell.
            kernel_prewarm: !faux
                && config()
                    .kernel
                    .as_ref()
                    .and_then(|kernel| kernel.prewarm)
                    .unwrap_or(true),
            compact: config().compaction.clone().unwrap_or_default(),
            kernels: yi_runtime::fetch::KernelServiceMap::new(),
        },
    );
    drop(wiring);
    if let Some(check) = &config().check
        && let Some(gate) = check.gate.clone().filter(|gate| !gate.trim().is_empty())
    {
        host.gate_with(gate.clone(), check.gate_budget_s);
        yi_runtime::harness::bind_gate(&work, gate);
    }
    if !faux {
        for why in yi_runtime::classifier::attach(&session, &work, &home, &config()) {
            eprintln!("warning: {why}");
        }
    }
    for why in yi_runtime::spend::attach_configured(&session, config().spend.as_ref(), &sessions) {
        eprintln!("warning: {why}");
    }
    yi_runtime::cache_miss::attach(&session);
    let lane = yi_runtime::lane::land::LaneHandle::new(
        lane,
        pool,
        configured_lanes().land,
        session.events_sender(),
        session.heartbeat_hook(),
    );
    lane.hold_container(container);
    session.set_lane(lane);
    Ok((session, host))
}

fn plans_dir(workspace: &std::path::Path) -> std::path::PathBuf {
    yi_runtime::plan::resolve_plans_dir(configured_plans_dir(workspace), workspace)
}

/// `plans.dir`, relative to the workspace root unless absolute. Unset leaves
/// the resolver's own `.yi/plans` default in place.
fn configured_plans_dir(workspace: &std::path::Path) -> Option<std::path::PathBuf> {
    let config = config();
    let path = std::path::PathBuf::from(config.plans.as_ref()?.dir.as_deref()?);
    Some(if path.is_absolute() {
        path
    } else {
        workspace.join(path)
    })
}

/// Invariant: an MCP read runs as a one-shot child of `yi mcp`, so no socket or token lives
/// in this process; the server segment of `mcp://<server>/<uri>` is a connected session name.
struct McpOneShot;

impl yi_runtime::fetch::McpResourceRead for McpOneShot {
    fn read(&self, server: &str, resource: &str) -> Result<String, String> {
        let session = format!("@{server}");
        mcp_page::call(&["--json", &session, "resources-read", resource], None)
    }

    /// The kernel's connect: the entry is read from `config` by the `<file>:<entry>` form, so
    /// no workspace file, and no other name, is consulted (D296).
    fn connect_server(
        &self,
        config: &std::path::Path,
        entry: &str,
        session: &str,
    ) -> Result<String, String> {
        let reference = format!("{}:{entry}", config.display());
        let session = format!("@{session}");
        mcp_page::call(&["--json", "connect", &reference, &session], None)
    }

    fn invoke(&self, args: &[&str], stop: &yi_runtime::CancelFlag) -> Result<String, String> {
        mcp_page::call(args, Some(stop))
    }
}

/// A preview unless `--fix`, as `yi doctor` is: deleting is the act the user asks for.
fn run_gc(args: &Args) -> i32 {
    if !args.fix {
        println!("preview: `yi gc --fix` removes and trims what these lines count");
    }
    use yi_runtime::retention as kept;
    let reports = kept::sweep(home(), !args.fix);
    (reports.iter().filter(|report| !report.is_empty())).for_each(|report| println!("{report}"));
    let (found, bytes) = kept::transcripts_size(home());
    println!(
        "transcripts: {found}, {}, never removed by age",
        kept::size(bytes)
    );
    (kept::images(home()).iter().chain(&kept::stranded(home())))
        .for_each(|line| println!("{line}"));
    let cwd = effective_cwd(args);
    if let Ok(pool) = yi_runtime::lane::Pool::open(home(), &cwd, lanes::lane_slots()) {
        match pool.gc(&cwd, !args.fix) {
            Ok(lines) => (lines.iter().chain(&kept::branches(home(), &cwd)))
                .for_each(|line| println!("{line}")),
            Err(error) => {
                eprintln!("error: worktrees: {error}");
                return 1;
            }
        }
    }
    0
}

fn run_why(args: &Args) -> i32 {
    let cwd = effective_cwd(args);
    let options = why::Options {
        plans_dir: plans_dir(&cwd),
        cwd,
        json: args.json,
    };
    why::run(&args.prompt, &options)
}

fn run_plan(args: &Args) -> i32 {
    let cwd = effective_cwd(args);
    let options = plan::Options {
        plans_dir: plans_dir(&cwd),
        session_dir: default_session_dir(args),
        cwd,
        json: args.json,
    };
    plan::run(&args.prompt, &options)
}

/// Would this run, and why. The same `decide()` the tool seam calls, so the
/// answer is the decision itself.
fn run_gate(args: &Args) -> i32 {
    let command = args.prompt.trim();
    if command.is_empty() {
        eprintln!("usage: yi gate [--auto|--confirm|--yolo|--noclip] [--json] <command>");
        return 2;
    }
    let report = yi_runtime::gate::explain(command, args.mode, &effective_cwd(args));
    if args.json {
        print_json(serde_json::to_string(&report.to_json()));
    } else {
        print!("{}", yi_runtime::gate::render(&report));
    }
    i32::from(!report.allowed())
}

fn session_provider(session: &AgentSession) -> &std::sync::Arc<ProviderStream> {
    session.provider_arc()
}

fn default_session_dir(args: &Args) -> std::path::PathBuf {
    let dir = (args.session_dir.as_ref()).map_or_else(|| home().join(".yi/sessions"), Into::into);
    effective_cwd(args).join(dir)
}

fn session_repo(args: &Args) -> yi_runtime::session_store::JsonlRepo {
    yi_runtime::session_store::JsonlRepo::new(
        default_session_dir(args),
        effective_cwd(args).display().to_string(),
    )
}

fn current_thread() -> Result<tokio::runtime::Runtime, i32> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            eprintln!("error: {error}");
            1
        })
}

fn schema(args: &Args) -> Option<Result<yi_runtime::schema::Schema, String>> {
    args.schema.as_deref().map(yi_runtime::schema::Schema::load)
}

fn print_line(encoded: serde_json::Result<String>) -> serde_json::Result<()> {
    println!("{}", encoded?);
    Ok(())
}

fn print_json(encoded: serde_json::Result<String>) {
    if let Err(error) = print_line(encoded) {
        eprintln!("error: a --json line did not encode: {error}");
    }
}

/// A flag names what the user wants now, a resumed session what they wanted last time.
/// Flags apply after `attach_store` or `--continue --model X` silently keeps the old model.
fn repin(args: &Args, session: &AgentSession) {
    if args.model_pinned
        && let Ok(model) = resolve(&args.model)
    {
        session.set_model(model);
    }
    if let Some(effort) = args.thinking {
        session.set_effort(effort);
    }
}

/// The session a run records into, settled before the session is built so its wiring can key
/// the family board by the id (D242); the file itself is created only by [`attach_store`].
pub(crate) struct SessionTarget {
    pub(crate) id: String,
    exists: bool,
}

pub(crate) fn session_target(args: &Args) -> SessionTarget {
    let mut repo = session_repo(args);
    let existing = match &args.resume {
        Resume::Fresh => None,
        Resume::Leaf => sessions::latest_id(&mut repo),
        Resume::Named(id) => Some(id.clone()),
    };
    match existing {
        Some(id) => SessionTarget { id, exists: true },
        None => SessionTarget {
            id: yi_runtime::session_store::IdGenerator::new().next_id(),
            exists: false,
        },
    }
}

/// X1: every `yi ask` turn is recorded, so `--continue` has a leaf to resume.
fn attach_store(
    args: &Args,
    session: &AgentSession,
    target: &SessionTarget,
) -> Result<String, String> {
    use yi_runtime::session_store::{CreateOptions, SessionRepo, lock_session};
    let mut repo = session_repo(args);
    let store = if target.exists {
        repo.open(&target.id)
    } else {
        repo.create(CreateOptions {
            id: Some(target.id.clone()),
            ..CreateOptions::default()
        })
    }
    .map_err(|error| error.to_string())?;
    if let Some(name) = args.name.clone().filter(|_| !target.exists) {
        (lock_session(&store).set_name(Some(name))).map_err(|error| error.to_string())?;
    }
    let id = lock_session(&store).metadata().id.clone();
    let attaching = yi_types::trace::span("attach_store.session");
    session
        .attach_store(store)
        .map_err(|error| error.to_string())?;
    drop(attaching);
    if let Some(lane) = session.lane() {
        let _span = yi_types::trace::span("attach_store.bind_lane");
        if let Err(error) = lane.bind_session(&id) {
            eprintln!("warning: lane: {error}");
        }
        lane.reattach();
    }
    let _span = yi_types::trace::span("attach_store.repin");
    repin(args, session);
    Ok(id)
}

/// Checkpoints (§7.7) restore the files the last turn changed, from the cwd's leaf session.
fn run_undo(args: &Args) -> i32 {
    use yi_runtime::session_store::SessionRepo;
    let cwd = effective_cwd(args);
    let mut repo = session_repo(args);
    let id = match &args.resume {
        Resume::Named(id) => Some(id.clone()),
        _ => sessions::latest_id(&mut repo),
    };
    let Some(id) = id else {
        eprintln!("error: no session for this directory");
        return 1;
    };
    let store = match repo.open(&id) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    if args.prompt.trim() == "list" {
        return list_checkpoints(&store, args.json);
    }
    match yi_runtime::undo(&store, &cwd, home()) {
        ref outcome @ yi_runtime::UndoOutcome::Restored { ref changes, .. } => {
            report_undo(changes, outcome.scoped(), args.json);
            0
        }
        yi_runtime::UndoOutcome::NoCheckpoint => {
            eprintln!("error: session {id} has no checkpoint to restore");
            1
        }
        yi_runtime::UndoOutcome::Failed(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn list_checkpoints(store: &yi_runtime::session_store::SharedSession, json: bool) -> i32 {
    use yi_types::checkpoint::CheckpointAt;
    let recorded = yi_runtime::recorded(store);
    if json {
        let rows: Vec<serde_json::Value> = recorded
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "tree": entry.data.tree,
                    "at": entry.data.at,
                    "timestamp": entry.timestamp,
                })
            })
            .collect();
        print_json(serde_json::to_string(
            &serde_json::json!({ "checkpoints": rows }),
        ));
        return 0;
    }
    if recorded.is_empty() {
        println!("no checkpoints recorded");
        return 0;
    }
    let now = yi_runtime::session_store::now_ms();
    for entry in &recorded {
        let at = match &entry.data.at {
            CheckpointAt::TurnStart => "turn start",
            CheckpointAt::TurnEnd => "turn end",
            CheckpointAt::Undo => "undo",
            CheckpointAt::Other(name) => name,
        };
        let age = yi_runtime::session_store::age_label(now.saturating_sub(entry.timestamp));
        let tree = entry.data.tree.get(..8).unwrap_or(&entry.data.tree);
        println!("{tree}  {at:<10}  {age:>8}");
    }
    0
}

fn report_undo(changes: &[yi_runtime::Change], scoped: bool, json: bool) {
    let described: Vec<serde_json::Value> = changes
        .iter()
        .map(|change| {
            serde_json::json!({
                "path": change.path.display().to_string(),
                "action": match change.kind {
                    yi_runtime::ChangeKind::Restored => "restored",
                    yi_runtime::ChangeKind::Deleted => "deleted",
                    yi_runtime::ChangeKind::Kept => "kept",
                },
            })
        })
        .collect();
    if json {
        print_json(serde_json::to_string(
            &serde_json::json!({ "reverted": described, "scoped": scoped }),
        ));
        return;
    }
    let notes = yi_runtime::undo_notes(changes, scoped);
    if changes.is_empty() && notes.is_empty() {
        println!("nothing to revert");
        return;
    }
    for change in changes {
        let action = match change.kind {
            yi_runtime::ChangeKind::Restored => "restored",
            yi_runtime::ChangeKind::Deleted => "deleted ",
            yi_runtime::ChangeKind::Kept => continue,
        };
        println!("{action}  {}", change.path.display());
    }
    for note in notes {
        println!("{note}");
    }
}

fn yi_ai_key(provider: &str) -> Option<yi_runtime::auth::Secret> {
    yi_runtime::auth::api_key(provider)
}
fn yi_loop_default() -> yi_runtime::ExecutionMode {
    yi_runtime::ExecutionMode::Sequential
}

mod login;
mod shells;
use shells::{run_attach, run_console_command, run_serve_command, run_tui_command};

/// `yi mcp` answers before argument parsing: it takes the raw argv the one-shot CLI owns.
fn mcp_fast_path() {
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        let config = config();
        let mcp = config.mcp.as_ref();
        if mcp.and_then(|mcp| mcp.enabled) != Some(true) {
            eprintln!(
                "error: mcp is disabled; set {{\"mcp\": {{\"enabled\": true}}}} in ~/.yi/config.json"
            );
            std::process::exit(2);
        }
        let raw: Vec<String> = std::env::args().skip(2).collect();
        let token_store = mcp.and_then(|mcp| mcp.token_store.as_deref());
        let version = env!("ARCHITECTURE_VERSION");
        std::process::exit(yi_mcp_cli::run(&raw, token_store, version));
    }
}

fn main() {
    yi_runtime::image::boot();
    yi_runtime::health::set_build(env!("ARCHITECTURE_VERSION"));
    early::early();
    if let Err(error) = load_config() {
        eprintln!("error: {error}");
        std::process::exit(2);
    }
    login::fast_path();
    mcp_fast_path();
    let args = parse_args().unwrap_or_else(|error| {
        eprintln!("error: {error}");
        std::process::exit(2);
    });
    let code = dispatch(args);
    yi_runtime::stop::end_jobs();
    yi_runtime::lsp_service::finish();
    std::process::exit(code);
}

fn dispatch(args: Args) -> i32 {
    use std::io::IsTerminal;
    if args.help || (args.command == "help" && args.prompt.is_empty()) {
        print!("{}", commands::help());
        return 0;
    }
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let word = match args.command.as_str() {
        "" if !terminal => {
            println!(
                "yi {}: not a terminal; `yi ask <prompt>` answers once; `yi serve` / `yi rpc` / `yi acp` serve a program",
                env!("ARCHITECTURE_VERSION")
            );
            return 0;
        }
        "" if args.solo => "tui",
        "" => "console",
        word => word,
    };
    if let Some(verb) = commands::find(word) {
        return commands::run(verb, &args);
    }
    if args.prompt.is_empty() && commands::stops(word) {
        eprintln!(
            "error: `yi {word}` is not a command; stop yi with `yi kill`; to ask the model: yi ask {word}"
        );
        return 2;
    }
    if args.prompt.is_empty()
        && let Some(verb) = commands::near(word)
    {
        eprintln!("error: did you mean \"{verb}\"? to ask the model: yi ask {word}");
        return 2;
    }
    // §17.1: `yi <prompt words>` opens the TUI on a TTY, plain ask otherwise.
    let mut full = args.command.clone();
    if !args.prompt.is_empty() {
        full.push(' ');
        full.push_str(&args.prompt);
    }
    if terminal {
        return run_tui_command(&args, Some(full));
    }
    let mut ask_args = args.clone();
    ask_args.prompt = full;
    ask::run(&ask_args)
}

fn run_version(_: &Args) -> i32 {
    println!("yi {}", env!("ARCHITECTURE_VERSION"));
    0
}

fn run_ask(args: &Args) -> i32 {
    if !args.check.is_empty() && args.prompt.is_empty() {
        return ask_check::probe_only(args);
    }
    if args.prompt.is_empty() {
        eprintln!("usage: yi ask [--model provider/id] [--json] [--deadline secs] <prompt | ->");
        return 2;
    }
    ask::run(args)
}

fn run_rpc(args: &Args) -> i32 {
    let stop = yi_runtime::stop::Stop::client();
    let runtime = match current_thread() {
        Ok(runtime) => runtime,
        Err(code) => return code,
    };
    let (session, host) = {
        let _guard = runtime.enter();
        match build_session(args, None, None, None, false, [false; 2]) {
            Ok(built) => built,
            Err(refused) => return exit_refused(refused),
        }
    };
    let options = rpc::RpcOptions {
        session_dir: default_session_dir(args),
        cwd: effective_cwd(args),
    };
    stop.attend(|| {});
    let lane = session.lane();
    let code = rpc::run_rpc(session, &options, &runtime, stop);
    // A client that hung up ends its children first, so none of their lanes outlives it.
    end_host(runtime, &host, SHUTDOWN_GRACE);
    release_lane(lane.as_deref());
    code
}

fn run_acp(args: &Args) -> i32 {
    let configured = (config().permissions.as_ref()).and_then(|p| p.allow.clone());
    let launched = (args.wall(&effective_cwd(args), &effective_cwd(args)))
        .and_then(|_| args.allow_rules(&configured.unwrap_or_default()))
        .and_then(|_| args.name_free());
    let name = match launched {
        Ok(name) => name,
        Err(refused) => return exit_refused(refused),
    };
    let runtime = match current_thread() {
        Ok(runtime) => runtime,
        Err(code) => return code,
    };
    let build_args = args.acp_launch();
    let defaults_args = args.clone();
    let admit_args = build_args.clone();
    let build: yi_acp::SessionBuilder = {
        let runtime_handle = runtime.handle().clone();
        std::sync::Arc::new(move |asker, shower, session, words| {
            let _guard = runtime_handle.enter();
            let kind = acp_session_kind(build_args.headless);
            let shown = |refused: Refused| format!("{} [{}]", refused.reason, refused.class);
            let given = words.map_or_else(|| Ok(build_args.clone()), |w| build_args.with_words(w));
            let args = given.and_then(|args| args.kept(session)).map_err(shown)?;
            build_session(&args, asker, shower, session, false, kind).map_err(shown)
        })
    };
    let headless = args.headless;
    let options = yi_acp::AcpOptions {
        session_dir: default_session_dir(args),
        cwd: effective_cwd(args),
        home: home().to_path_buf(),
        build,
        admit: std::sync::Arc::new(move |words| admit_args.admit(words)),
        agent_version: env!("ARCHITECTURE_VERSION").to_owned(),
        name,
        defaults: std::sync::Arc::new(move || {
            reload_config();
            let args = refreshed(&defaults_args);
            session_defaults(&args.model, args.thinking.unwrap_or_default(), args.mode)
        }),
        notice: std::sync::Arc::new(move || user_config::start_notice(headless)),
    };
    yi_acp::run_acp(options, runtime)
}

fn run_sessions(args: &Args) -> i32 {
    let options = sessions::Options {
        session_dir: default_session_dir(args),
        cwd: effective_cwd(args).display().to_string(),
        json: args.json,
        socket: crate::shells::daemon_socket(args),
    };
    sessions::run(&args.prompt, &options)
}

fn run_stats(args: &Args) -> i32 {
    let cwd = effective_cwd(args);
    let options = stats::Options {
        session_dir: default_session_dir(args),
        plans_dir: plans_dir(&cwd),
        cwd: cwd.display().to_string(),
        json: args.json,
        query: args.stats.clone(),
    };
    stats::run(&args.prompt, &options)
}

fn run_tui(args: &Args) -> i32 {
    run_tui_command(args, (!args.prompt.is_empty()).then(|| args.prompt.clone()))
}
