//! A host over faux children for the lease tests: what each build was handed, what the parent
//! was told, and a store the lease journal lands in.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub(crate) use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_runtime::{
    AgentSession, ProviderStream, SessionConfig, SubagentHost, SubagentHostOptions, Wall,
};
use yi_types::lease::LeaseRecord;
use yi_types::message::{AgentMessage, StopReason};

/// The `details.errorKind` a tool's refusal names, `untagged` when it names none: what the
/// tool-failure census reads.
pub fn refusal_kind(tool: &dyn yi_tools::Tool, args: serde_json::Value) -> String {
    let input = args.as_object().cloned().unwrap_or_default();
    let output = tool.execute(input, &yi_tools::ToolContext::new(std::env::temp_dir()));
    assert!(output.is_error, "{args}");
    output.result.details["errorKind"]
        .as_str()
        .unwrap_or("untagged")
        .to_owned()
}

/// A finished reply that reports it cost `dollars`: what a priced provider's terminal message
/// carries and the faux provider's own replies never do.
pub fn priced_reply(text: &str, dollars: f64) -> AgentMessage {
    let mut message = faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
    if let AgentMessage::Assistant { usage, .. } = &mut message {
        usage.input = 100;
        usage.output = 20;
        usage.total_tokens = 120;
        usage.cost.total = serde_json::Number::from_f64(dollars).unwrap_or_else(|| 0.into());
    }
    message
}

pub fn hung_up(text: &str) -> AgentMessage {
    let mut message = faux_assistant_message(vec![faux_text(text)], StopReason::Error);
    if let AgentMessage::Assistant { error_message, .. } = &mut message {
        *error_message = Some("the provider hung up".to_owned());
    }
    message
}

pub fn child_session(
    build: yi_runtime::ChildBuild<'_>,
    provider: Arc<ProviderStream>,
) -> AgentSession {
    AgentSession::new(
        SessionConfig {
            system_prompt: "child sys".to_owned(),
            model: build.model,
            thinking_level: build.thinking,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        provider,
    )
}

pub struct Built {
    pub wall: Wall,
    pub deadline: Option<std::time::Duration>,
    pub tokens: Option<u64>,
    pub read_timeout_secs: Option<u64>,
}

pub struct Family {
    /// The host the next child built gets as its own, as a supervisor has.
    pub nested: Arc<Mutex<Option<Arc<SubagentHost>>>>,
    pub host: Arc<SubagentHost>,
    pub built: Arc<Mutex<Vec<Built>>>,
    pub notices: Arc<Mutex<Vec<String>>>,
    /// What the parent was told beside those, and whether it woke for it.
    pub reports: Arc<Mutex<Vec<(AgentMessage, bool)>>>,
    pub store: yi_session::SharedSession,
    /// Set, the parent has no transcript: every lease journal write is refused.
    pub unplugged: Arc<std::sync::atomic::AtomicBool>,
    pub events: tokio::sync::broadcast::Sender<yi_types::event::AgentEvent>,
    pub scripts: Arc<Mutex<VecDeque<Vec<AgentMessage>>>>,
    pub hold: Arc<yi_runtime::provider::FauxHold>,
    /// The dollars of every reply billed to the parent, in order.
    pub billed: Arc<Mutex<Vec<f64>>>,
}

/// How many usage rows the store booked under a cause `wanted` accepts.
pub fn booked(
    store: &yi_session::SharedSession,
    wanted: impl Fn(&str) -> bool,
) -> Result<usize, yi_session::SessionError> {
    let records =
        yi_session::lock_session(store).find_records(&yi_session::RecordQuery::default())?;
    let usage = records.into_iter().filter(|record| matches!(record, yi_types::record::LaneRecord::Usage { cause, .. } if wanted(cause)));
    Ok(usage.count())
}

pub fn memory_store(id: &str) -> yi_session::SharedSession {
    Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: id.to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )))
}

pub async fn wait_until(within_ms: u64, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(within_ms);
    while std::time::Instant::now() <= deadline {
        if ready() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    ready()
}

pub async fn wait_for_path(path: &Path, message: &str) -> Result<(), Box<dyn std::error::Error>> {
    for _ in 0..200 {
        if path.exists() {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    Err(message.into())
}

/// Runs `test` again in a fresh test-binary process with the supplied environment, echoing its
/// output.
pub fn rerun_test(
    test: &str,
    env: &[(&str, &std::ffi::OsStr)],
) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    let mut command = yi_tools::command(std::env::current_exe()?);
    command.args(["--exact", test, "--nocapture"]);
    for (name, value) in env {
        command.env(name, value);
    }
    let output = command.output()?;
    print!("{}", String::from_utf8_lossy(&output.stdout));
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    Ok(output)
}

pub fn rerun_with_levers(
    test: &str,
    child: &str,
    levers: &str,
) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    let dir = crate::scratch::Scratch::new("yi-levers-rerun")?;
    let overrides = dir.join("levers.json");
    std::fs::write(&overrides, levers)?;
    rerun_test(
        test,
        &[
            (child, std::ffi::OsStr::new("1")),
            ("YI_LEVERS", overrides.as_os_str()),
        ],
    )
}

/// `hold` makes every child run that shell command first, so its turn stays open; each
/// reply bills 120 tokens and costs a quarter dollar.
pub fn family(
    dir: PathBuf,
    cwd: PathBuf,
    store: yi_session::SharedSession,
    hold: Option<&'static str>,
) -> Family {
    family_with_slots(dir, cwd, store, hold, 2, 0, 1)
}

pub fn family_with_slots(
    dir: PathBuf,
    cwd: PathBuf,
    store: yi_session::SharedSession,
    hold: Option<&'static str>,
    lane_slots: u8,
    depth: u8,
    max_depth: u8,
) -> Family {
    family_build(dir, cwd, store, hold, lane_slots, depth, max_depth)
}

fn family_build(
    dir: PathBuf,
    cwd: PathBuf,
    store: yi_session::SharedSession,
    hold: Option<&'static str>,
    lane_slots: u8,
    depth: u8,
    max_depth: u8,
) -> Family {
    let built: Arc<Mutex<Vec<Built>>> = Arc::default();
    let scripts: Arc<Mutex<VecDeque<Vec<AgentMessage>>>> = Arc::default();
    let queued = Arc::clone(&scripts);
    let nested: Arc<Mutex<Option<Arc<SubagentHost>>>> = Arc::default();
    let rows = Arc::clone(&nested);
    let hold_stream = Arc::new(yi_runtime::provider::FauxHold::default());
    let hold_child = Arc::clone(&hold_stream);
    let notices: Arc<Mutex<Vec<String>>> = Arc::default();
    let (seen, told, journal) = (Arc::clone(&built), Arc::clone(&notices), store.clone());
    let reports: Arc<Mutex<Vec<(AgentMessage, bool)>>> = Arc::default();
    let heard = Arc::clone(&reports);
    let billed: Arc<Mutex<Vec<f64>>> = Arc::default();
    let bill = Arc::clone(&billed);
    let unplugged = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let plug = Arc::clone(&unplugged);
    let (events, _keep) = tokio::sync::broadcast::channel(256);
    yi_runtime::admission::fix_roomy_sample();
    let host = Arc::new(SubagentHost::new(SubagentHostOptions {
        own_name: "main".to_owned(),
        provider: Arc::new(ProviderStream::new(None)),
        depth,
        max_depth,
        max_children: 8,
        parent_session_dir: dir.join("children"),
        plans_dir: cwd.join(".yi/plans"),
        cwd,
        home: dir.join("home"),
        lane_slots,
        defaults: Arc::new(|| (faux_model(128_000), yi_types::model::Effort::Medium)),
        factory: Arc::new(move |build: yi_runtime::ChildBuild<'_>| {
            if let Ok(mut seen) = seen.lock() {
                seen.push(Built {
                    wall: build.wall.clone(),
                    deadline: build.deadline,
                    tokens: build.tokens,
                    read_timeout_secs: build.model.read_timeout_secs,
                });
            }
            if let Some(rows) = rows.lock().ok().and_then(|mut rows| rows.take()) {
                build.family.get_or_init(|| Arc::downgrade(&rows));
            }
            let mut provider = ProviderStream::new(None);
            provider.faux_hold = Arc::clone(&hold_child);
            let provider = Arc::new(provider);
            let scripted = queued.lock().ok().and_then(|mut queue| queue.pop_front());
            let tools = hold.is_some() || scripted.is_some();
            let script = match scripted {
                Some(script) => script,
                None => {
                    let mut script = Vec::new();
                    if let Some(command) = hold {
                        let mut args = serde_json::Map::new();
                        args.insert("command".to_owned(), command.into());
                        let call = faux_tool_call("call-1", "bash", args);
                        script.push(faux_assistant_message(vec![call], StopReason::ToolUse));
                    }
                    script.push(priced_reply("ok", 0.25));
                    script
                }
            };
            provider.queue_faux(script);
            let wall = build.wall.clone();
            let cwd = build.cwd.map_or_else(std::env::temp_dir, PathBuf::from);
            let mut child = child_session(build, provider);
            if tools {
                child.set_wall(wall);
                child.use_tools(yi_tools::builtin_tools(), cwd, None);
            }
            Ok(child)
        }),
        notice: Arc::new(move |text: &str, _| {
            if let Ok(mut told) = told.lock() {
                told.push(text.to_owned());
            }
        }),
        events: events.clone(),
        parent_messages: Arc::new(Vec::new),
        report: Arc::new(move |message, wakes| {
            if let Ok(mut heard) = heard.lock() {
                heard.push((message, wakes));
            }
        }),
        attribute: Arc::new(move |usage| {
            if let Ok(mut billed) = bill.lock() {
                billed.push(usage.cost.total.as_f64().unwrap_or(0.0));
            }
        }),
        store: Arc::new(move || {
            (!plug.load(std::sync::atomic::Ordering::SeqCst)).then(|| journal.clone())
        }),
        family_live: yi_runtime::fetch::KernelServiceMap::new(),
    }));
    Family {
        nested,
        scripts,
        hold: hold_stream,
        billed,
        host,
        built,
        notices,
        reports,
        store,
        unplugged,
        events,
    }
}

impl Family {
    pub fn queue(&self, script: Vec<AgentMessage>) -> Result<(), String> {
        self.scripts
            .lock()
            .map(|mut queue| queue.push_back(script))
            .map_err(|_| "script queue poisoned".to_owned())
    }

    pub fn journal(&self) -> Vec<LeaseRecord> {
        let query = yi_session::EntryQuery {
            custom_type: Some("lease".to_owned()),
            order: yi_session::EntryOrder::OldestFirst,
            ..yi_session::EntryQuery::default()
        };
        let entries = yi_session::lock_session(&self.store).find_entries(&query);
        entries
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| match entry {
                yi_types::entry::Entry::Custom { data, .. } => serde_json::from_value(data?).ok(),
                _ => None,
            })
            .collect()
    }

    pub fn extensions(&self) -> Vec<yi_types::lease::LeaseExtension> {
        let query = yi_session::EntryQuery {
            custom_type: Some("lease_extended".to_owned()),
            order: yi_session::EntryOrder::OldestFirst,
            ..yi_session::EntryQuery::default()
        };
        yi_session::lock_session(&self.store)
            .find_entries(&query)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| match entry {
                yi_types::entry::Entry::Custom { data, .. } => serde_json::from_value(data?).ok(),
                _ => None,
            })
            .collect()
    }

    pub fn state_of(&self, name: &str) -> Option<String> {
        let status = self.host.status();
        let members = status["members"].as_array()?;
        let member = members.iter().find(|member| member["name"] == name)?;
        member["state"].as_str().map(str::to_owned)
    }

    /// Polls, never sleeps blind: returns as soon as the child reads `state`.
    pub async fn reaches(&self, name: &str, state: &str) -> bool {
        for _ in 0..400 {
            if self.state_of(name).as_deref() == Some(state) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        false
    }
}

/// A builtin tool behind the runtime's URL routing, run once: its text and whether it refused.
pub fn routed_tool(
    resolver: &Arc<yi_runtime::fetch::Resolver>,
    name: &str,
    input: serde_json::Value,
) -> Result<(String, bool), Box<dyn std::error::Error>> {
    let mut tools: Vec<Arc<dyn yi_tools::Tool>> = yi_tools::builtin_tools()
        .into_iter()
        .filter(|tool| tool.name() == name)
        .collect();
    yi_runtime::fetch::route_urls(&mut tools, resolver);
    let input = input.as_object().cloned().ok_or("input is not an object")?;
    let output = tools
        .first()
        .ok_or("no such tool")?
        .execute(input, &yi_tools::ToolContext::new(std::env::temp_dir()));
    let text = yi_types::message::join_text(&output.result.content, "\n");
    Ok((text, output.is_error))
}

/// The #1184 gate's report.py output: 301 lines, the fact on line 219.
pub fn report_output() -> String {
    let mut lines: Vec<String> = (0..300)
        .map(|i| format!("setting_{i:03} = fb3f5c"))
        .collect();
    lines.insert(218, "release_id = rel-09d88875".to_owned());
    lines.join("\n")
}

/// The git on `PATH` before any shim is put ahead of it.
pub fn real_git() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    Ok(std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .ok_or("no git on PATH")?)
}

/// `script` as `<dir>/git` ahead of the real git on `PATH`, which it execs afterwards. nextest
/// gives each test its own process, so the shim reaches no other test.
pub fn shim_git(dir: &Path, script: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = stand_in_git(dir, script)?;
    unsafe { std::env::set_var("PATH", path) };
    Ok(())
}

/// Writes that git and gives the `PATH` it is first on.
pub fn stand_in_git(
    dir: &Path,
    script: &str,
) -> Result<std::ffi::OsString, Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let real = real_git()?;
    std::fs::create_dir_all(dir)?;
    let body = format!("#!/bin/sh\n{script}\nexec '{}' \"$@\"\n", real.display());
    std::fs::write(dir.join("git"), body)?;
    std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755))?;
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let first = std::iter::once(dir.to_path_buf());
    Ok(std::env::join_paths(
        first.chain(std::env::split_paths(&path)),
    )?)
}
