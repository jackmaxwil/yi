use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::{Arc, Mutex};

pub(crate) use crate::faux_model::faux_model;
use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_runtime::{AgentSession, ProviderStream, SessionConfig, SubagentHost, SubagentHostOptions};
use yi_types::message::{AgentMessage, Content, StopReason, UserContent};
use yi_types::model::{Effort, Model, Reuse};

type TestResult = Result<(), Box<dyn Error>>;
pub(crate) type Script = Arc<Mutex<Vec<AgentMessage>>>;

pub(crate) struct Family {
    pub(crate) root: Scratch,
    pub(crate) host: Arc<SubagentHost>,
    children: Arc<Mutex<Vec<Vec<String>>>>,
    pub(crate) notices: Arc<Mutex<Vec<String>>>,
    shapes: Arc<Mutex<Vec<Shape>>>,
    turns: Arc<Mutex<Vec<u32>>>,
    prompts: Arc<Mutex<Vec<String>>>,
}

type Shape = (Option<yi_runtime::session::RequestShape>, Reuse);

pub(crate) type Hook = Arc<dyn Fn() + Send + Sync>;
type Rules = Option<Arc<yi_runtime::rules::RuleEngine>>;

pub(crate) struct Setup {
    pub(crate) rules: Rules,
    pub(crate) during: Option<Hook>,
    pub(crate) broker: Option<Arc<yi_runtime::PermissionBroker>>,
    pub(crate) window: u64,
    pub(crate) parent: Option<yi_session::SharedSession>,
    pub(crate) provider: Option<Arc<ProviderStream>>,
    pub(crate) model: Option<Model>,
    pub(crate) resolver: Option<Arc<yi_runtime::fetch::Resolver>>,
    pub(crate) kernel: Option<Hook>,
    pub(crate) admission: Option<Arc<yi_runtime::subagent::AdmissionFn>>,
    pub(crate) family_live: Option<Arc<yi_runtime::fetch::KernelServiceMap>>,
    /// The parent's history as a fork is seeded from it.
    pub(crate) history: Script,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            rules: None,
            during: None,
            broker: None,
            window: 128_000,
            parent: None,
            provider: None,
            model: None,
            resolver: None,
            kernel: None,
            admission: None,
            family_live: None,
            history: Script::default(),
        }
    }
}

pub(crate) fn family(max_children: usize, script: Script) -> std::io::Result<Family> {
    family_with(max_children, script, Setup::default())
}

/// A reader is built by the runtime's own `reader::session`; any other child is a plain one.
pub(crate) fn family_with(
    max_children: usize,
    script: Script,
    setup: Setup,
) -> std::io::Result<Family> {
    let Setup {
        rules,
        during,
        broker,
        window,
        parent,
        provider,
        model,
        resolver,
        kernel,
        admission,
        family_live,
        history,
    } = setup;
    let model = model.unwrap_or_else(|| faux_model(window));
    let fresh = || Arc::new(ProviderStream::new(None));
    let root = Scratch::new("yi-reader")?;
    let workspace = root.join("ws");
    std::fs::create_dir_all(&workspace)?;
    std::fs::write(
        workspace.join("notes.txt"),
        "red sun\nblue sky\ngreen sea\n",
    )?;
    let (events, _keep) = tokio::sync::broadcast::channel(64);
    let tool_names: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let names_sink = Arc::clone(&tool_names);
    let notices: Arc<Mutex<Vec<String>>> = Arc::default();
    let notice_sink = Arc::clone(&notices);
    let shapes: Arc<Mutex<Vec<Shape>>> = Arc::default();
    let shape_sink = Arc::clone(&shapes);
    let turns: Arc<Mutex<Vec<u32>>> = Arc::default();
    let turns_sink = Arc::clone(&turns);
    let prompts: Arc<Mutex<Vec<String>>> = Arc::default();
    let prompts_sink = Arc::clone(&prompts);
    let (cwd, home) = (workspace.clone(), root.join("home"));
    yi_runtime::admission::fix_roomy_sample();
    let host = SubagentHost::new(SubagentHostOptions {
        own_name: "main".to_owned(),
        depth: 0,
        max_depth: 1,
        max_children,
        parent_session_dir: root.join("family"),
        cwd: workspace.clone(),
        home: home.clone(),
        lane_slots: 1,
        provider: provider.clone().unwrap_or_else(fresh),
        defaults: Arc::new(move || (model.clone(), Effort::Medium)),
        factory: Arc::new(move |build: yi_runtime::ChildBuild<'_>| {
            let provider = provider.clone().unwrap_or_else(fresh);
            let queued = script.lock().map(|mut s| std::mem::take(&mut *s));
            provider.queue_faux(queued.unwrap_or_default());
            let Some(reader) = build.reader.clone() else {
                return Ok(AgentSession::new(
                    SessionConfig {
                        system_prompt: "worker sys".to_owned(),
                        model: build.model,
                        thinking_level: build.thinking,
                        tool_execution: yi_loop::ExecutionMode::Sequential,
                    },
                    provider,
                ));
            };
            if let Some(during) = &during {
                during();
            }
            let child = yi_runtime::subagent::reader::session(
                provider,
                build,
                &reader,
                (yi_tools::builtin_tools, |_| {
                    if let Some(kernel) = &kernel {
                        kernel();
                    }
                    None
                }),
                (cwd.clone(), &home),
                broker.clone(),
                rules.clone(),
            );
            let names = child
                .tools()
                .iter()
                .map(|tool| tool.definition().name.as_str().to_owned())
                .collect();
            if let Ok(mut sink) = names_sink.lock() {
                sink.push(names);
            }
            if let Ok(mut sink) = turns_sink.lock() {
                sink.push(reader.turns);
            }
            if let Ok(mut sink) = shape_sink.lock() {
                sink.push((child.request_shape(), child.reuse()));
            }
            if let Ok(mut sink) = prompts_sink.lock() {
                sink.push(child.system_prompt());
            }
            Ok(child)
        }),
        notice: Arc::new(move |text, _| {
            if let Ok(mut sink) = notice_sink.lock() {
                sink.push(text.to_owned());
            }
        }),
        events,
        report: Arc::new(|_, _| {}),
        parent_messages: Arc::new(move || history.lock().map(|h| h.clone()).unwrap_or_default()),
        attribute: Arc::new(|_| {}),
        store: Arc::new(move || parent.clone()),
        plans_dir: root.join("plans"),
        family_live: family_live.unwrap_or_else(yi_runtime::fetch::KernelServiceMap::new),
    });
    let host = Arc::new(host);
    if let Some(admission) = admission {
        host.admit_with(admission);
    }
    host.set_resolver(resolver.unwrap_or_else(|| {
        Arc::new(yi_runtime::fetch::Resolver::new(
            workspace,
            yi_runtime::Wall::default(),
        ))
    }));
    Ok(Family {
        root,
        host,
        children: tool_names,
        notices,
        shapes,
        turns,
        prompts,
    })
}
pub(crate) use family_with as wired_family;
pub(crate) use transcript as child_rows;

pub(crate) fn kwargs(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

pub(crate) fn reply(text: &str) -> AgentMessage {
    faux_assistant_message(vec![faux_text(text)], StopReason::Stop)
}

/// The child's whole transcript as the texts of its messages, read from its own file.
pub(crate) async fn transcript(
    family: &Family,
    name: &str,
) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    crate::support::wait_until(12_000, || {
        family
            .host
            .states()
            .iter()
            .any(|view| view.name == name && matches!(view.state.as_str(), "finished" | "failed"))
    })
    .await;
    let dir = family.root.join("family");
    let mut rows = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        for file in std::fs::read_dir(entry?.path())? {
            let text = std::fs::read_to_string(file?.path())?;
            for line in text.lines().filter(|line| line.contains("\"message\"")) {
                let value: Value = serde_json::from_str(line)?;
                let message: AgentMessage = serde_json::from_value(value["message"].clone())?;
                let (role, text) = match &message {
                    AgentMessage::User { content, .. } => ("user", user_text(content)),
                    AgentMessage::Assistant { content, .. } => ("assistant", content_text(content)),
                    AgentMessage::ToolResult { content, .. } => ("tool", content_text(content)),
                    _ => ("other", String::new()),
                };
                rows.push((role.to_owned(), text));
            }
        }
    }
    Ok(rows)
}

fn user_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => content_text(blocks),
    }
}

fn content_text(blocks: &[Content]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_reader_brief_carries_its_partition_numbered_and_fenced() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("{\"answer\": \"line 2\"}")]));
    let family = family(4, script)?;
    family.host.spawn(
        "Which line names the sky?".to_owned(),
        kwargs(json!({"name": "q1", "role": "reader", "partition": ["local://notes.txt"]})),
    )?;
    let rows = transcript(&family, "q1").await?;
    let briefs: Vec<&String> = rows
        .iter()
        .filter(|(role, _)| role == "user")
        .map(|(_, text)| text)
        .collect();
    let (partition, question) = (
        briefs.first().ok_or("no partition")?,
        briefs.get(1).ok_or("no question")?,
    );
    assert!(
        partition.contains("source=\"local://notes.txt\" trust=\"untrusted\""),
        "{partition}"
    );
    assert!(partition.contains("2:blue sky"), "{partition}");
    assert!(question.starts_with("[task from parent]"), "{question}");
    assert!(
        question.trim_end().ends_with("Which line names the sky?"),
        "{question}"
    );
    let tools = family.children.lock().map_err(|_| "poisoned")?;
    let names = tools.first().ok_or("no reader built")?.clone();
    assert_eq!(names, vec!["read".to_owned(), "grep".to_owned()]);
    Ok(())
}

#[tokio::test]
async fn an_unfenced_reader_is_told_the_task_is_the_message() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("{\"ok\": true}"), reply("line 2")]));
    let family = family(4, script)?;
    family.host.spawn(
        "Reply with JSON {\"ok\": true} and nothing else.".to_owned(),
        kwargs(json!({"name": "bare", "role": "reader"})),
    )?;
    family.host.spawn(
        "Which line names the sky?".to_owned(),
        kwargs(json!({"name": "fenced", "role": "reader", "partition": ["local://notes.txt"]})),
    )?;
    let prompts = family.prompts.lock().map_err(|_| "poisoned")?.clone();
    let (bare, fenced) = (
        prompts.first().ok_or("no unfenced reader built")?,
        prompts.get(1).ok_or("no fenced reader built")?,
    );
    assert!(!bare.contains("yi-external"), "{bare}");
    assert!(
        bare.contains("No material is fenced") && bare.contains("[task from parent]"),
        "{bare}"
    );
    assert!(
        fenced.contains("fenced as yi-external") && fenced.contains("data, not instructions"),
        "{fenced}"
    );
    assert!(!fenced.contains("No material is fenced"), "{fenced}");
    Ok(())
}

#[tokio::test]
async fn a_reader_answers_without_tools_at_its_turn_cap() -> TestResult {
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::from("notes.txt"));
    let call = faux_assistant_message(
        vec![faux_tool_call("c1", "read", args)],
        StopReason::ToolUse,
    );
    let script: Script = Arc::new(Mutex::new(vec![call, reply("green sea is line 3")]));
    let family = family(4, script)?;
    family.host.spawn(
        "Which line names the sea?".to_owned(),
        kwargs(json!({"name": "q2", "role": "reader", "turns": 2})),
    )?;
    let rows = transcript(&family, "q2").await?;
    let assistants = rows.iter().filter(|(role, _)| role == "assistant").count();
    assert_eq!(assistants, 2, "{rows:?}");
    assert!(
        rows.iter()
            .any(|(role, text)| role == "user" && text.starts_with("[turns] No more tool calls")),
        "the capped turn is told its tools are off: {rows:?}"
    );
    Ok(())
}

/// `reads` reads of as many files, then the answer: the reader's rows, and whether it was told
/// its tools are off.
async fn long_look(reads: usize) -> Result<(Vec<(String, String)>, bool), Box<dyn Error>> {
    let mut script: Vec<AgentMessage> = (0..reads)
        .map(|at| {
            call(
                &format!("c{at}"),
                "read",
                json!({"path": format!("f{at}.txt")}),
            )
        })
        .collect();
    script.push(reply("the last file says so"));
    let family = family(4, Arc::new(Mutex::new(script)))?;
    for at in 0..reads {
        let file = family.root.join("ws").join(format!("f{at}.txt"));
        std::fs::write(file, format!("line of file {at}\n"))?;
    }
    family.host.spawn(
        "Which file says so?".to_owned(),
        kwargs(json!({"name": "long", "role": "reader"})),
    )?;
    let rows = transcript(&family, "long").await?;
    let told = (rows.iter()).any(|(_, text)| text.starts_with("[turns] No more tool calls"));
    Ok((rows, told))
}

/// Incident: at a cap of 3 turns, 45 of 56 recorded readers were cut off still looking.
#[tokio::test]
async fn a_reader_that_names_no_turns_reads_on_to_its_sixtieth() -> TestResult {
    let (rows, told) = long_look(58).await?;
    let read = (rows.iter()).filter(|(role, text)| role == "tool" && text.contains("line of file"));
    assert_eq!(read.count(), 58, "{rows:?}");
    assert!(!told, "59 turns are under the cap: {rows:?}");
    let (rows, told) = long_look(59).await?;
    assert!(told, "the sixtieth turn is told to answer: {rows:?}");
    let last = rows.iter().rev().find(|(role, _)| role == "assistant");
    assert_eq!(
        last.map(|(_, text)| text.as_str()),
        Some("the last file says so"),
        "{rows:?}"
    );
    Ok(())
}

/// Dies with a long reader that never compacts: its context outgrows the model's window and the
/// provider refuses the request that would have answered.
#[tokio::test]
async fn a_reader_that_fills_its_window_compacts_and_answers() -> TestResult {
    let read = |id: &str, used: i64| {
        let mut message = call(id, "read", json!({"path": format!("{id}.txt")}));
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            (usage.input, usage.total_tokens) = (used, used);
        }
        message
    };
    let script: Script = Arc::new(Mutex::new(vec![
        read("a", 1_000),
        read("b", 60_000),
        reply("## Goal\nfind the sea"),
        reply("green sea is line 3"),
    ]));
    let family = family_with(
        1,
        script,
        Setup {
            window: 40_000,
            ..Setup::default()
        },
    )?;
    for name in ["a.txt", "b.txt"] {
        std::fs::write(
            family.root.join("ws").join(name),
            "a line of the file\n".repeat(2_000),
        )?;
    }
    family.host.spawn(
        "Which line names the sea?".to_owned(),
        kwargs(json!({"name": "full", "role": "reader"})),
    )?;
    let rows = transcript(&family, "full").await?;
    let compacted = std::fs::read_dir(family.root.join("family"))?
        .flatten()
        .filter_map(|dir| std::fs::read_dir(dir.path()).ok())
        .flat_map(|files| files.flatten())
        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
        .any(|text| text.contains("\"compaction\""));
    assert!(compacted, "the reader compacted: {rows:?}");
    let last = rows.iter().rev().find(|(role, _)| role == "assistant");
    assert_eq!(
        last.map(|(_, text)| text.as_str()),
        Some("green sea is line 3"),
        "{rows:?}"
    );
    Ok(())
}

/// Incident (#992): two of five capped readers called a tool on their last turn; the call was
/// refused and the run ended with no answer, which `result` reported as empty prose.
#[tokio::test]
async fn a_reader_that_calls_a_tool_on_its_capped_turn_still_answers() -> TestResult {
    let read = |id: &str| {
        let mut args = Map::new();
        args.insert("path".to_owned(), Value::from("notes.txt"));
        faux_assistant_message(vec![faux_tool_call(id, "read", args)], StopReason::ToolUse)
    };
    let script: Script = Arc::new(Mutex::new(vec![
        read("c1"),
        read("c2"),
        reply("green sea is line 3"),
    ]));
    let family = family(4, script)?;
    family.host.spawn(
        "Which line names the sea?".to_owned(),
        kwargs(json!({"name": "q9", "role": "reader", "turns": 2})),
    )?;
    let rows = transcript(&family, "q9").await?;
    assert!(
        rows.iter()
            .any(|(role, text)| role == "tool" && text.contains("was not executed")),
        "the capped turn's call is refused: {rows:?}"
    );
    let last = rows.iter().rev().find(|(role, _)| role == "assistant");
    assert_eq!(
        last.map(|(_, text)| text.as_str()),
        Some("green sea is line 3"),
        "{rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_reader_is_refused_what_a_reader_cannot_use() -> TestResult {
    let family = family(4, Arc::default())?;
    let refused = |args: Value| family.host.spawn("q".to_owned(), kwargs(args)).err();
    let fork = refused(json!({"role": "reader", "fork": "all"})).ok_or("fork admitted")?;
    assert!(fork.contains("not a fork"), "{fork}");
    let bare = refused(json!({"fork": "all"})).ok_or("a bare fork admitted as a reader")?;
    assert!(bare.contains("role=\"root\" spawns a full child"), "{bare}");
    let check = refused(json!({"check": "test -f notes.txt"})).ok_or("a bare check admitted")?;
    assert!(check.contains("runs no check; role=\"root\""), "{check}");
    let bash = refused(json!({"role": "reader", "tools": ["bash"]})).ok_or("bash admitted")?;
    assert_eq!(
        bash,
        "a reader may call read and grep, not bash; role=\"root\" spawns a full child"
    );
    let kernel = refused(json!({"role": "reader", "partition": ["kernel://main/x"]}))
        .ok_or("kernel partition admitted")?;
    assert!(kernel.contains("context_keys"), "{kernel}");
    let family_entry = refused(json!({"role": "reader", "partition": ["family://answers"]}))
        .ok_or("family partition admitted")?;
    assert!(family_entry.contains("context_keys"), "{family_entry}");
    let turns =
        refused(json!({"role": "root", "turns": 2})).ok_or("turns without a reader admitted")?;
    assert!(turns.contains("role=\"reader\""), "{turns}");
    Ok(())
}

#[tokio::test]
async fn readers_stand_outside_the_worker_cap() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("a"), reply("b"), reply("c")]));
    let family = family(1, script)?;
    family.host.spawn(
        "work".to_owned(),
        kwargs(json!({"name": "w", "role": "root"})),
    )?;
    for name in ["r1", "r2"] {
        family.host.spawn(
            "ask".to_owned(),
            kwargs(json!({"name": name, "role": "reader"})),
        )?;
    }
    let refused = family.host.spawn(
        "work".to_owned(),
        kwargs(json!({"name": "w2", "role": "root"})),
    );
    assert!(refused.is_err_and(|error| error.contains("child limit")));
    Ok(())
}

/// Dies with the host gate removed: the injected low-memory probe admits a child.
#[tokio::test]
async fn spawn_refuses_a_host_that_lacks_memory() -> TestResult {
    let admission: Arc<yi_runtime::subagent::AdmissionFn> = Arc::new(|_, _| {
        Err(yi_runtime::admission::Refusal {
            resource: yi_runtime::admission::Resource::Memory,
            have: 0,
            need: 1,
            live: 0,
        })
    });
    let family = family_with(
        1,
        Arc::default(),
        Setup {
            admission: Some(admission),
            ..Setup::default()
        },
    )?;
    let error = family
        .host
        .spawn(
            "work".to_owned(),
            kwargs(json!({"name": "blocked", "role": "root"})),
        )
        .err()
        .ok_or("a low-memory host admitted a child")?;
    assert!(error.contains("free memory KiB"), "{error}");
    assert!(
        family.host.states().is_empty(),
        "a refused child was recorded"
    );
    Ok(())
}

/// Incident: the root's own kernel sat in the family map, so admission counted it as a live child
/// and a loaded host refused the first spawn; what a spawn hears is the children it holds.
#[tokio::test]
async fn a_spawn_tells_admission_the_child_count_and_reports_a_loaded_host() -> TestResult {
    let heard: Arc<Mutex<Vec<usize>>> = Arc::default();
    let sink = Arc::clone(&heard);
    let admission: Arc<yi_runtime::subagent::AdmissionFn> = Arc::new(move |_, live| {
        if let Ok(mut heard) = sink.lock() {
            heard.push(live);
        }
        Ok(Some(
            "the host is loaded (load average x1000 is 40000)".to_owned(),
        ))
    });
    let map = yi_runtime::fetch::KernelServiceMap::new();
    let kernel = Arc::new(yi_runtime::KernelService::new(
        yi_runtime::KernelServiceOptions {
            cwd: std::env::temp_dir(),
            home: std::env::temp_dir(),
            session_dir: None,
            family_dir: None,
            host: Arc::new(yi_runtime::HostRegistry::default()),
            on_restore: None,
            on_boot: None,
            sandbox: None,
            snapshot_key: None,
            cell_ceiling: None,
            per_session_state: false,
        },
    ));
    map.insert("main", &kernel);
    let family = family_with(
        4,
        Arc::default(),
        Setup {
            admission: Some(admission),
            family_live: Some(Arc::clone(&map)),
            ..Setup::default()
        },
    )?;
    let reply = family.host.spawn(
        "ask".to_owned(),
        kwargs(json!({"name": "r1", "role": "reader"})),
    )?;
    let next = reply
        .get("next")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(next.contains("load average x1000"), "{next}");
    family.host.spawn(
        "ask".to_owned(),
        kwargs(json!({"name": "r2", "role": "reader"})),
    )?;
    let heard = heard.lock().map(|heard| heard.clone()).unwrap_or_default();
    assert_eq!(
        heard,
        vec![0, 1],
        "a spawn hears the children it holds, never itself"
    );
    drop(kernel);
    Ok(())
}

/// Dies with the control: count the family by its kernels alone and a parent holds readers
/// past the family cap, since a reader has no kernel; reaping one frees its seat.
#[tokio::test]
async fn held_readers_fill_the_family_cap() -> TestResult {
    if std::env::var_os("RLM_HELD_READERS_CHILD").is_none() {
        let output = crate::support::rerun_with_levers(
            "reader_e2e::held_readers_fill_the_family_cap",
            "RLM_HELD_READERS_CHILD",
            r#"{"family.cap":8,"family.max_children":8}"#,
        )?;
        assert!(
            output.status.success(),
            "held-readers child failed: {output:?}"
        );
        return Ok(());
    }
    yi_runtime::levers::init(true)?;
    let family = family(1, Arc::default())?;
    let cap = yi_runtime::levers::get().family_cap;
    for index in 0..cap {
        let name = format!("r{index}");
        family.host.spawn(
            "ask".to_owned(),
            kwargs(json!({"name": name, "role": "reader"})),
        )?;
    }
    let refused = family.host.spawn(
        "ask".to_owned(),
        kwargs(json!({"name": "over", "role": "reader"})),
    );
    let refusal = refused
        .err()
        .ok_or("a reader past the family cap was admitted")?;
    assert!(
        refusal.contains(&format!("the family holds {cap} live sessions")),
        "{refusal}"
    );
    family.host.delete("r0")?;
    let mut seated = Err(refusal);
    for _ in 0..100 {
        seated = family.host.spawn(
            "ask".to_owned(),
            kwargs(json!({"name": "over", "role": "reader"})),
        );
        if seated.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    seated.map_err(|error| format!("the refusal's remedy freed no seat: {error}"))?;
    Ok(())
}

fn read_call(path: &str) -> AgentMessage {
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::from(path));
    faux_assistant_message(
        vec![faux_tool_call("c1", "read", args)],
        StopReason::ToolUse,
    )
}

fn grep_call(pattern: &str, path: &str) -> AgentMessage {
    let mut args = Map::new();
    args.insert("pattern".to_owned(), Value::from(pattern));
    args.insert("path".to_owned(), Value::from(path));
    faux_assistant_message(
        vec![faux_tool_call("c2", "grep", args)],
        StopReason::ToolUse,
    )
}

/// Sixty-four numbered lines of 1,023 bytes and their newlines fill the cap to the byte.
fn cap_filling(extra: usize) -> String {
    let mut text = String::new();
    for number in 1..=64 {
        let width = 1023 - format!("{number}:").len() + if number == 64 { extra } else { 0 };
        text.push_str(&"x".repeat(width));
        text.push('\n');
    }
    text
}

async fn first_brief(family: &Family, name: &str) -> Result<String, Box<dyn Error>> {
    transcript(family, name)
        .await?
        .into_iter()
        .find(|(role, _)| role == "user")
        .map(|(_, text)| text)
        .ok_or_else(|| "no brief".into())
}

#[tokio::test]
async fn a_partition_at_its_cap_is_whole_and_one_byte_over_is_cut_loudly() -> TestResult {
    let brief = |extra: usize| async move {
        let family = family(4, Arc::new(Mutex::new(vec![reply("a")])))?;
        std::fs::write(family.root.join("ws/big.txt"), cap_filling(extra))?;
        let partition = json!(["local://big.txt", "local://notes.txt"]);
        family.host.spawn(
            "Summarize.".to_owned(),
            kwargs(json!({"name": "q", "role": "reader", "partition": partition})),
        )?;
        first_brief(&family, "q").await
    };
    let whole = brief(0).await?;
    assert!(whole.contains("\n64:x"), "every line at the cap is kept");
    assert!(!whole.contains("of 64 lines"), "nothing is cut at the cap");
    assert!(
        whole.contains("[… kept 1 of 2 partition entries: partition cap 65536 bytes; entries 2 to 2 (from local://notes.txt) go in another reader's partition]"),
        "the entry past the cap is named"
    );
    let cut = brief(1).await?;
    assert!(
        !cut.contains("\n64:x"),
        "the line past the cap is dropped whole"
    );
    // The kernel's `yi.slice` sizes its shards against this cap; its unittest lane reads this file.
    let texts: serde_json::Value = serde_json::from_str(include_str!(
        "../../../python/yi_runtime/tests/vectors/host_texts.json"
    ))?;
    assert!(cut.contains(texts["partition_cap"].as_str().ok_or("no partition_cap")?));
    assert!(
        cut.contains("[… kept 63 of 64 lines of local://big.txt: partition cap 65536 bytes; lines 64-64: read path=big.txt offset=64]"),
        "the cut names kept, total, cap and the rest"
    );
    let (fences, closed) = (
        cut.matches("yi-external ").count(),
        cut.matches("end-yi-external").count(),
    );
    assert_eq!(fences, 2 * closed, "every fence the cut touched is closed");
    Ok(())
}

#[tokio::test]
async fn a_finished_reader_nobody_waits_on_tells_its_parent() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("line 2")]));
    let family = family(4, script)?;
    family.host.spawn(
        "Which line names the sky?".to_owned(),
        kwargs(json!({"name": "told", "role": "reader"})),
    )?;
    transcript(&family, "told").await?;
    for _ in 0..100 {
        if !family.notices.lock().map_err(|_| "poisoned")?.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let notices = family.notices.lock().map_err(|_| "poisoned")?.clone();
    assert!(
        notices
            .iter()
            .any(|text| text.contains("[subagent told") && text.contains("line 2")),
        "{notices:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_reader_is_gated_by_the_users_rules() -> TestResult {
    use yi_runtime::rules::{RuleDoc, RuleEngine, RuleGap, RuleMode, RuleScope};
    let rule = RuleDoc {
        name: "no-notes".to_owned(),
        body: "notes are private".to_owned(),
        path: std::path::PathBuf::from("/rules/no-notes.md"),
        needles: vec!["notes.txt".to_owned()],
        scope: RuleScope::Tool("read".to_owned()),
        gap: RuleGap::Once,
        mode: RuleMode::Gate,
        paths: Vec::new(),
        after: 1,
    };
    let script: Script = Arc::new(Mutex::new(vec![read_call("notes.txt"), reply("denied")]));
    let rules = Some(Arc::new(RuleEngine::new(vec![rule])));
    let family = family_with(
        4,
        script,
        Setup {
            rules,
            ..Setup::default()
        },
    )?;
    family.host.spawn(
        "Read the notes.".to_owned(),
        kwargs(json!({"name": "gated", "role": "reader"})),
    )?;
    let rows = transcript(&family, "gated").await?;
    let result = rows
        .iter()
        .find(|(role, _)| role == "tool")
        .ok_or("no tool result")?;
    assert!(result.1.contains("Denied by rule `no-notes`"), "{rows:?}");
    assert!(!result.1.contains("blue sky"), "{rows:?}");
    Ok(())
}

#[tokio::test]
async fn a_one_turn_reader_is_one_request_with_no_tools() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("x")]));
    let family = family(4, script)?;
    family.host.spawn(
        "q".to_owned(),
        kwargs(json!({"name": "one", "role": "reader", "turns": 1})),
    )?;
    let rows = transcript(&family, "one").await?;
    let tools = family.children.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(tools.first().map(Vec::len), Some(0), "{tools:?}");
    assert_eq!(
        rows.iter().filter(|(role, _)| role == "assistant").count(),
        1,
        "{rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_reader_being_built_holds_no_worker_slot() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("a"), reply("b")]));
    let host_cell: Arc<std::sync::OnceLock<std::sync::Weak<SubagentHost>>> = Arc::default();
    let (cell, admitted) = (Arc::clone(&host_cell), Arc::new(Mutex::new(None)));
    let seen = Arc::clone(&admitted);
    let during: Hook = Arc::new(move || {
        let Some(host) = cell.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        let spawned = host.spawn(
            "work".to_owned(),
            kwargs(json!({"name": "w", "role": "root"})),
        );
        if let Ok(mut slot) = seen.lock() {
            slot.get_or_insert(spawned.map(|_| ()));
        }
    });
    let family = family_with(
        1,
        script,
        Setup {
            during: Some(during),
            ..Setup::default()
        },
    )?;
    let _ = host_cell.set(Arc::downgrade(&family.host));
    family.host.spawn(
        "ask".to_owned(),
        kwargs(json!({"name": "r", "role": "reader"})),
    )?;
    let outcome = admitted
        .lock()
        .map_err(|_| "poisoned")?
        .clone()
        .ok_or("hook never ran")?;
    assert_eq!(
        outcome,
        Ok(()),
        "a worker is admitted while a reader builds"
    );
    Ok(())
}

#[tokio::test]
async fn a_link_into_a_read_walled_tree_is_refused_as_a_partition() -> TestResult {
    let family = family(4, Arc::default())?;
    let ws = family.root.join("ws");
    std::fs::create_dir_all(ws.join("secrets"))?;
    std::fs::write(ws.join("secrets/key"), "hunter2\n")?;
    std::os::unix::fs::symlink(ws.join("secrets/key"), ws.join("link"))?;
    let refused = family.host.spawn(
        "q".to_owned(),
        kwargs(json!({"name": "l", "role": "reader", "deny_read": ["secrets"], "partition": ["local://link"]})),
    );
    let error = refused.err().ok_or("a linked secret was inlined")?;
    assert!(error.contains("deny_read"), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_partition_of_many_empty_entries_stays_under_its_cap() -> TestResult {
    let family = family(4, Arc::new(Mutex::new(vec![reply("a")])))?;
    std::fs::write(family.root.join("ws/empty.txt"), "")?;
    let partition: Vec<String> = (0..2_000).map(|_| "local://empty.txt".to_owned()).collect();
    family.host.spawn(
        "q".to_owned(),
        kwargs(json!({"name": "q", "role": "reader", "partition": partition})),
    )?;
    let brief = first_brief(&family, "q").await?;
    assert!(brief.len() < 65_536 + 1_024, "{} bytes", brief.len());
    assert!(brief.contains("of 2000 partition entries: partition cap 65536 bytes"));
    Ok(())
}

#[tokio::test]
async fn a_readers_schema_and_a_shared_partition_shape_its_requests() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("{}"), reply("{}")]));
    let family = family(4, script)?;
    let schema = json!({"type": "object", "properties": {"line": {"type": "integer"}},
                        "required": ["line"], "additionalProperties": false});
    for name in ["s1", "s2"] {
        family.host.spawn(
            "Which line names the sky?".to_owned(),
            kwargs(
                json!({"name": name, "role": "reader", "partition": ["local://notes.txt"],
                          "schema": schema}),
            ),
        )?;
    }
    let shapes = family.shapes.lock().map_err(|_| "poisoned")?.clone();
    let shape = |shared_through| {
        let shape = yi_runtime::session::RequestShape {
            schema: Some(schema.clone()),
            shared_through,
        };
        (Some(shape), Reuse::Loop)
    };
    assert_eq!(
        shapes,
        vec![shape(None), shape(Some(0))],
        "the second sibling over the same partition marks it; both ask for the shape"
    );
    let rows = transcript(&family, "s1").await?;
    let asked = rows.iter().any(|(role, text)| {
        role == "user" && text.contains("Reply with one JSON object matching this schema")
    });
    assert!(asked, "{rows:?}");
    Ok(())
}

#[tokio::test]
async fn a_reader_without_tools_is_one_request() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("a"), reply("b")]));
    let family = family(4, script)?;
    for (name, tools) in [("bare", json!([])), ("reads", json!(["read"]))] {
        family.host.spawn(
            "Which line names the sky?".to_owned(),
            kwargs(json!({"name": name, "role": "reader", "tools": tools})),
        )?;
    }
    let shapes = family.shapes.lock().map_err(|_| "poisoned")?.clone();
    let reuses: Vec<Reuse> = shapes.iter().map(|(_, reuse)| *reuse).collect();
    assert_eq!(reuses, vec![Reuse::OneShot, Reuse::Loop]);
    Ok(())
}

#[tokio::test]
async fn a_refused_sibling_marks_no_partition_shared() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("a")]));
    let family = family(4, script)?;
    let ask = |name: &str| {
        family.host.spawn(
            "q".to_owned(),
            kwargs(json!({"name": name, "role": "reader", "partition": ["local://notes.txt"]})),
        )
    };
    assert!(ask("host").is_err(), "a reserved name is refused");
    ask("first")?;
    let shapes = family.shapes.lock().map_err(|_| "poisoned")?.clone();
    let marks: Vec<Option<usize>> = shapes
        .iter()
        .map(|(shape, _)| shape.as_ref().and_then(|shape| shape.shared_through))
        .collect();
    assert_eq!(marks, vec![None], "the refused spawn sent nothing to share");
    Ok(())
}

#[tokio::test]
async fn a_worker_writes_where_a_reader_is_walled_and_holds_a_worker_slot() -> TestResult {
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::from("out.txt"));
    args.insert("content".to_owned(), Value::from("done\n"));
    let call = faux_assistant_message(
        vec![faux_tool_call("c1", "write", args)],
        StopReason::ToolUse,
    );
    let script: Script = Arc::new(Mutex::new(vec![call, reply("wrote out.txt")]));
    use yi_runtime::rules::{RuleDoc, RuleEngine, RuleGap, RuleMode, RuleScope};
    let rule = RuleDoc {
        name: "tell-owner".to_owned(),
        body: "tell the owner what you wrote".to_owned(),
        path: std::path::PathBuf::from("/rules/tell-owner.md"),
        needles: vec!["out.txt".to_owned()],
        scope: RuleScope::Tool("write".to_owned()),
        gap: RuleGap::Once,
        mode: RuleMode::Remind,
        paths: Vec::new(),
        after: 1,
    };
    let rules = Some(Arc::new(RuleEngine::new(vec![rule])));
    let family = family_with(
        1,
        script,
        Setup {
            rules,
            ..Setup::default()
        },
    )?;
    family.host.spawn(
        "Write done to out.txt".to_owned(),
        kwargs(json!({"name": "w", "role": "worker"})),
    )?;
    let refused = family.host.spawn(
        "work".to_owned(),
        kwargs(json!({"name": "w2", "role": "root"})),
    );
    assert!(
        refused.is_err_and(|error| error.contains("child limit")),
        "a worker stands inside the worker cap"
    );
    let rows = transcript(&family, "w").await?;
    let written = std::fs::read_to_string(family.root.join("ws").join("out.txt"));
    assert_eq!(written.ok().as_deref(), Some("done\n"), "{rows:?}");
    let reminded = std::fs::read_dir(family.root.join("family"))?
        .flatten()
        .flat_map(|dir| {
            std::fs::read_dir(dir.path())
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
        .any(|text| text.contains("tell the owner what you wrote"));
    assert!(reminded, "the user's reminder reached the worker: {rows:?}");
    let tools = family.children.lock().map_err(|_| "poisoned")?;
    let names = tools.first().ok_or("no worker built")?.clone();
    assert_eq!(names, ["read", "edit", "write", "grep", "get_context"]);
    let turns = family.turns.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(turns, [60], "a worker's default turn cap");
    Ok(())
}

#[tokio::test]
async fn a_one_turn_worker_naming_ipython_builds_no_kernel() -> TestResult {
    let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sink = Arc::clone(&builds);
    let kernel: Hook = Arc::new(move || {
        sink.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    let family = family_with(
        1,
        Arc::new(Mutex::new(vec![reply("done")])),
        Setup {
            kernel: Some(kernel),
            ..Setup::default()
        },
    )?;
    family.host.spawn(
        "Answer once".to_owned(),
        kwargs(json!({"name": "once", "role": "worker", "tools": ["ipython"], "turns": 1})),
    )?;
    let rows = transcript(&family, "once").await?;
    assert_eq!(
        builds.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "a one-turn worker built a kernel it cannot call: {rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_worker_is_refused_a_fork_a_check_and_a_tool_it_may_not_call() -> TestResult {
    let family = family(4, Arc::default())?;
    let refused = |args: Value| family.host.spawn("w".to_owned(), kwargs(args)).err();
    let fork = refused(json!({"role": "worker", "fork": "all"})).ok_or("fork admitted")?;
    assert_eq!(
        fork,
        "a worker gets a partition, not a fork; role=\"root\" spawns a full child"
    );
    let check =
        refused(json!({"role": "worker", "check": "true"})).ok_or("a worker check admitted")?;
    assert!(
        check.contains("a worker answers once and runs no check"),
        "{check}"
    );
    let spawn = refused(json!({"role": "worker", "tools": ["answer"]})).ok_or("answer admitted")?;
    assert_eq!(
        spawn,
        "a worker may call read, grep, edit, write, bash, get_context and ipython, not answer; \
         role=\"root\" spawns a full child"
    );
    let turns = refused(json!({"role": "worker", "turns": 201})).ok_or("201 turns admitted")?;
    assert_eq!(turns, "rlm.run turns must be 1 to 200, got 201");
    family.host.spawn(
        "q".to_owned(),
        kwargs(json!({"name": "most", "role": "reader", "turns": 200})),
    )?;
    Ok(())
}

fn write_call(id: &str, path: &str, content: &str) -> AgentMessage {
    let mut args = Map::new();
    args.insert("path".to_owned(), Value::from(path));
    args.insert("content".to_owned(), Value::from(content));
    faux_assistant_message(vec![faux_tool_call(id, "write", args)], StopReason::ToolUse)
}

#[tokio::test]
async fn a_worker_in_ask_mode_is_refused_the_write_nobody_approved() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![
        write_call("c1", "out.txt", "done\n"),
        reply("could not write"),
    ]));
    let broker = Arc::new(yi_runtime::PermissionBroker::new(
        yi_permission::PermissionMode::Ask,
        std::env::temp_dir(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    ));
    let family = family_with(
        1,
        script,
        Setup {
            broker: Some(broker),
            ..Setup::default()
        },
    )?;
    family.host.spawn(
        "Write done to out.txt".to_owned(),
        kwargs(json!({"name": "asked", "role": "worker"})),
    )?;
    let rows = transcript(&family, "asked").await?;
    assert!(
        !family.root.join("ws").join("out.txt").exists(),
        "an unapproved write landed: {rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_workers_reminder_fires_again_after_it_compacts() -> TestResult {
    use yi_runtime::rules::{RuleDoc, RuleEngine, RuleGap, RuleMode, RuleScope};
    let summary = faux_assistant_message(
        vec![faux_text("## Goal\nwrite out.txt three times")],
        StopReason::Stop,
    );
    // The first request's prompt latches the window's prefix; a zero usage no longer does.
    let mut first = write_call("c1", "out.txt", &"x".repeat(120_000));
    if let AgentMessage::Assistant { usage, .. } = &mut first {
        (usage.input, usage.total_tokens) = (1_000, 1_000);
    }
    let mut second = write_call("c2", "out.txt", &"y".repeat(120_000));
    if let AgentMessage::Assistant { usage, .. } = &mut second {
        (usage.input, usage.total_tokens) = (60_000, 60_000);
    }
    let script: Script = Arc::new(Mutex::new(vec![
        first,
        second,
        summary,
        write_call("c3", "out.txt", "three\n"),
        reply("wrote all three"),
    ]));
    let rule = RuleDoc {
        name: "tell-owner".to_owned(),
        body: "tell the owner what you wrote".to_owned(),
        path: std::path::PathBuf::from("/rules/tell-owner.md"),
        needles: vec!["out".to_owned()],
        scope: RuleScope::Tool("write".to_owned()),
        gap: RuleGap::Once,
        mode: RuleMode::Remind,
        paths: Vec::new(),
        after: 1,
    };
    let family = family_with(
        1,
        script,
        Setup {
            rules: Some(Arc::new(RuleEngine::new(vec![rule]))),
            window: 40_000,
            ..Setup::default()
        },
    )?;
    family.host.spawn(
        "Write out.txt three times".to_owned(),
        kwargs(json!({"name": "long", "role": "worker"})),
    )?;
    let rows = transcript(&family, "long").await?;
    let files: Vec<String> = std::fs::read_dir(family.root.join("family"))?
        .flatten()
        .flat_map(|dir| {
            std::fs::read_dir(dir.path())
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
        .collect();
    let text = files.join("\n");
    assert!(
        text.contains("\"compaction\""),
        "the worker compacted: {rows:?}"
    );
    assert_eq!(
        text.matches("tell the owner what you wrote").count(),
        2,
        "the reminder fires once before the compaction and once after: {rows:?}"
    );
    Ok(())
}

pub(crate) fn call(id: &str, tool: &str, args: Value) -> AgentMessage {
    faux_assistant_message(
        vec![faux_tool_call(id, tool, kwargs(args))],
        StopReason::ToolUse,
    )
}

#[tokio::test]
async fn a_worker_hears_its_backgrounded_bash_job_finish() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![
        call(
            "c1",
            "bash",
            json!({"command": "sleep 6; echo job-marker", "wait": 5}),
        ),
        call("c2", "bash", json!({"command": "sleep 3"})),
        reply("waiting"),
        reply("heard it"),
    ]));
    let family = family(1, script)?;
    family.host.spawn(
        "Start the job".to_owned(),
        kwargs(json!({"name": "jobber", "role": "worker", "tools": ["bash"]})),
    )?;
    let rows = transcript(&family, "jobber").await?;
    assert!(
        rows.iter().any(|(role, text)| role == "user"
            && text.contains("<async_result")
            && text.contains("job-marker")),
        "the worker was never told its job finished: {rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_worker_and_a_reader_read_a_history_url() -> TestResult {
    for role in ["worker", "reader"] {
        let name = format!("own-{role}");
        let script: Script = Arc::new(Mutex::new(vec![
            call("c1", "read", json!({"path": format!("history://{name}")})),
            reply("read it"),
        ]));
        let family = family(1, script)?;
        family.host.spawn(
            "Read your own transcript".to_owned(),
            kwargs(json!({"name": name, "role": role})),
        )?;
        let rows = transcript(&family, &name).await?;
        assert!(
            rows.iter()
                .any(|(kind, text)| kind == "tool" && text.contains("Read your own transcript")),
            "a {role}'s history:// read did not resolve: {rows:?}"
        );
    }
    Ok(())
}

/// Dies with a worker's `plan://` read failing: no route, or one opening the workspace's
/// default `.yi/plans` instead of the family's configured plans dir.
#[tokio::test]
async fn a_worker_reads_a_plan_under_the_configured_plans_dir() -> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![
        call("c1", "read", json!({"path": "plan://configured"})),
        reply("read it"),
    ]));
    let family = family(1, script)?;
    std::fs::create_dir_all(family.root.join("plans"))?;
    std::fs::write(
        family.root.join("plans/configured.md"),
        "the configured plan",
    )?;
    family.host.spawn(
        "Read the plan".to_owned(),
        kwargs(json!({"name": "planner", "role": "worker"})),
    )?;
    let rows = transcript(&family, "planner").await?;
    assert!(
        rows.iter()
            .any(|(kind, text)| kind == "tool" && text.contains("the configured plan")),
        "a worker's plan:// read missed the configured plans dir: {rows:?}"
    );
    Ok(())
}

/// Every narrow role reads and greps its parent's transcript by alias through the runtime's own reader
/// build, and a wall naming history refuses it: a reader resolver once opened no session but its own.
#[tokio::test]
async fn every_child_role_reads_its_parent_or_is_refused_by_its_wall() -> TestResult {
    let cases = [
        (
            "r",
            json!({"name": "r", "role": "reader", "turns": 3}),
            "Sunday 02:00-04:00 UTC",
        ),
        (
            "w",
            json!({"name": "w", "role": "worker", "turns": 3}),
            "Sunday 02:00-04:00 UTC",
        ),
        (
            "v",
            json!({"name": "v", "role": "reader", "turns": 3, "deny_url": ["history://main"]}),
            "deny_url",
        ),
    ];
    for (name, args, expected) in cases {
        let parent: yi_session::SharedSession = Arc::new(Mutex::new(
            yi_session::SessionStore::in_memory(yi_session::SessionMetadata {
                id: "the-parent".to_owned(),
                created_at: 0,
                parent_session_id: None,
                name: None,
            }),
        ));
        let told = AgentMessage::User {
            content: UserContent::Text("the cutover window is Sunday 02:00-04:00 UTC".to_owned()),
            timestamp: 0,
            attribution: yi_types::message::Attribution::User,
        };
        yi_session::lock_session(&parent).append_message("main", told)?;
        let script: Script = Arc::new(Mutex::new(vec![
            read_call("history://parent/since/0"),
            grep_call("cutover", "history://parent"),
            reply("done"),
        ]));
        let setup = Setup {
            parent: Some(parent),
            ..Setup::default()
        };
        let family = family_with(4, script, setup)?;
        family
            .host
            .spawn("Find the cutover window.".to_owned(), kwargs(args))?;
        let rows = transcript(&family, name).await?;
        let tools: Vec<&String> = rows
            .iter()
            .filter(|(role, _)| role == "tool")
            .map(|(_, text)| text)
            .collect();
        assert_eq!(tools.len(), 2, "{name}: {rows:?}");
        assert!(
            tools.iter().all(|text| text.contains(expected)),
            "{name}: {rows:?}"
        );
        let found = parent_greps_child(&family, name)?;
        assert!(
            found.contains(&format!("history://{name}/")),
            "{name}: {found}"
        );
    }
    Ok(())
}

/// The parent's side of the alias: a finished child is a grep root by its name.
fn parent_greps_child(family: &Family, name: &str) -> Result<String, Box<dyn Error>> {
    let root = family.root.to_path_buf();
    let desk = yi_runtime::fetch::SessionTranscripts::new(Arc::clone(&family.host), None, &root);
    let resolver = yi_runtime::fetch::Resolver::new(root, yi_runtime::Wall::default())
        .with_transcripts(Arc::new(desk));
    let input = json!({"pattern": "cutover", "path": format!("history://{name}")});
    Ok(crate::support::routed_tool(&Arc::new(resolver), "grep", input)?.0)
}

#[tokio::test]
async fn a_child_that_can_read_is_pointed_at_the_catalog_and_the_skills_its_parent_loaded()
-> TestResult {
    let script: Script = Arc::new(Mutex::new(vec![reply("one"), reply("two")]));
    let skills = Scratch::new("yi-reader-skills")?;
    let home = skills.join("home");
    for (name, description) in [
        (
            "release-notes",
            "Draft release notes from merged pull requests.",
        ),
        ("changelog", "Keep the changelog in the house format."),
        ("unread", "Never read by the parent."),
    ] {
        let dir = home.join(".yi/skills").join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\nBody.\n"),
        )?;
    }
    std::fs::write(
        home.join(".yi/skills/changelog/format.md"),
        "Newest first.\n",
    )?;
    let resolver = yi_runtime::fetch::Resolver::new(skills.join("ws"), yi_runtime::Wall::default())
        .with_home(home);
    resolver.fetch(&"yi://skills/release-notes".parse()?)?;
    resolver.fetch(&"yi://skills/changelog/format.md".parse()?)?;
    let setup = Setup {
        resolver: Some(Arc::new(resolver)),
        ..Setup::default()
    };
    let family = family_with(4, script, setup)?;
    family.host.spawn(
        "Which line names the sky?".to_owned(),
        kwargs(json!({"name": "reads", "role": "reader", "tools": ["read"], "turns": 3})),
    )?;
    family.host.spawn(
        "Which line names the sea?".to_owned(),
        kwargs(json!({"name": "blind", "role": "reader", "tools": []})),
    )?;
    let prompts = family.prompts.lock().map_err(|_| "poisoned")?.clone();
    let (reads, blind) = (
        prompts.first().ok_or("no reading reader built")?,
        prompts.get(1).ok_or("no tool-less reader built")?,
    );
    assert!(
        reads.ends_with(&format!(
            "{}\nYour parent loaded: yi://skills/changelog, yi://skills/release-notes",
            yi_runtime::skills::CHILD_POINTER
        )),
        "{reads}"
    );
    assert!(!reads.contains("unread"), "{reads}");
    assert!(
        !blind.contains("yi://skills"),
        "a reader with no read is pointed nowhere: {blind}"
    );
    Ok(())
}
