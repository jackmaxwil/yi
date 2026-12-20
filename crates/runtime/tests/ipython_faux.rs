use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_loop::ExecutionMode;
use yi_runtime::kernel_tools::ipython_tool;
use yi_runtime::{
    AgentSession, HostRegistry, KernelService, KernelServiceOptions, ProviderStream, SessionConfig,
};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo};
use yi_types::event::AgentEvent;
use yi_types::message::StopReason;

fn session(provider: Arc<ProviderStream>) -> AgentSession {
    AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    )
}

fn service(registry: HostRegistry) -> Arc<KernelService> {
    Arc::new(KernelService::new(KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: home(),
        session_dir: None,
        family_dir: None,
        host: Arc::new(registry),
        on_restore: None,
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    }))
}

fn bare_service(cell_ceiling: Option<std::time::Duration>) -> Arc<KernelService> {
    let mut registry = HostRegistry::default();
    registry.register("model.info", |_payload| {
        Box::pin(async {
            Ok(serde_json::Map::from_iter([(
                "input".to_owned(),
                serde_json::json!(["text", "image"]),
            )]))
        })
    });
    Arc::new(KernelService::new(KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: home(),
        session_dir: None,
        family_dir: None,
        host: Arc::new(registry),
        on_restore: None,
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling,
    }))
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

#[tokio::test]
async fn ipython_tool_runs_a_cell_through_the_full_agent_loop() -> Result<(), Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    let mut call_args = serde_json::Map::new();
    call_args.insert(
        "code".to_owned(),
        serde_json::json!("state = 21\nprint('kernel says', state * 2)"),
    );
    let mut second_args = serde_json::Map::new();
    second_args.insert("code".to_owned(), serde_json::json!("state + 1"));
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "ipython", call_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(
            vec![faux_tool_call("call-2", "ipython", second_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut session = session(provider);
    let service = bare_service(None);
    let mut tools = yi_tools::builtin_tools();
    tools.push(ipython_tool(Arc::clone(&service), None));
    session.use_tools(tools, std::env::temp_dir(), None);

    let mut events = session.subscribe();
    session.prompt("run some python")?;
    session.wait_idle().await;
    service.dispose().await;

    let mut results = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::ToolExecutionEnd {
            result, is_error, ..
        } = event
        {
            assert!(!is_error, "ipython cell failed: {result:?}");
            for content in result.content {
                if let yi_types::message::Content::Text { text, .. } = content {
                    results.push(text);
                }
            }
        }
    }
    assert_eq!(results.len(), 2, "both ipython calls must produce results");
    assert!(
        results[0].contains("kernel says 42"),
        "first cell stdout missing: {}",
        results[0]
    );
    assert!(
        results[1].contains("22"),
        "namespace must persist between tool calls: {}",
        results[1]
    );
    Ok(())
}

/// Six of eight dogfood trials called `rlm` without `await`: such a spawn runs once, after the cell.
#[tokio::test]
async fn an_unawaited_spawn_runs_once_after_the_cell_and_says_so() -> Result<(), Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    let mut call_args = serde_json::Map::new();
    call_args.insert("code".to_owned(), serde_json::json!("print(rlm.run('x'))"));
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "ipython", call_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut session = session(provider);
    let mut registry = HostRegistry::default();
    let spawns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&spawns);
    registry.register("rlm.run", move |_payload| {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async {
            let handle = serde_json::json!({"rlm_child_id": "sub-1", "name": "x", "session_dir": "/tmp/sub-1", "model": "faux/faux-1"});
            handle.as_object().cloned().ok_or_else(|| "handle".to_owned())
        })
    });
    let service = service(registry);
    let mut tools = yi_tools::builtin_tools();
    tools.push(ipython_tool(Arc::clone(&service), None));
    session.use_tools(tools, std::env::temp_dir(), None);

    let mut events = session.subscribe();
    session.prompt("spawn a child")?;
    session.wait_idle().await;
    service.dispose().await;

    let mut texts = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::ToolExecutionEnd { result, .. } = event {
            for content in result.content {
                if let yi_types::message::Content::Text { text, .. } = content {
                    texts.push(text);
                }
            }
        }
    }
    let cell = texts.first().ok_or("the ipython call produced no result")?;
    let note = cell.find("rlm.run() was not awaited, so the cell got a coroutine object");
    assert!(
        cell.find("<coroutine object ") < note && note < cell.find("RLMSpawnHandle(name='x'"),
        "the cell prints the coroutine, then the note with the spawned handle: {cell}"
    );
    assert_eq!(
        spawns.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "{cell}"
    );
    assert!(!cell.contains("never awaited"), "{cell}");
    Ok(())
}

/// Incident: a `while True:` cell had no clock but the interrupt, so it held the turn until
/// harbor killed the container (the 2026-09-10 harness audit, B6).
#[tokio::test]
async fn a_cell_that_never_returns_is_aborted_at_the_ceiling() -> Result<(), Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    let mut call_args = serde_json::Map::new();
    call_args.insert(
        "code".to_owned(),
        serde_json::json!(
            "import time\nprint('started', flush=True)\nwhile True:\n    time.sleep(0.1)"
        ),
    );
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "ipython", call_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut session = session(provider);
    let service = bare_service(Some(std::time::Duration::from_secs(1)));
    // The boot (and a cold venv build) stays off the clock under test.
    service.prewarm().await;
    let mut tools = yi_tools::builtin_tools();
    tools.push(ipython_tool(Arc::clone(&service), None));
    session.use_tools(tools, std::env::temp_dir(), None);

    let mut events = session.subscribe();
    session.prompt("loop forever")?;
    let settled =
        tokio::time::timeout(std::time::Duration::from_secs(30), session.wait_idle()).await;
    service.dispose().await;
    settled.map_err(|_| "a cell with a 1 s ceiling was still running after 30 s")?;

    let mut ends = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::ToolExecutionEnd {
            result, is_error, ..
        } = event
        {
            for content in result.content {
                if let yi_types::message::Content::Text { text, .. } = content {
                    ends.push((is_error, text));
                }
            }
        }
    }
    let (is_error, cell) = ends.first().ok_or("the ipython call produced no result")?;
    assert!(
        *is_error && cell.contains("started") && cell.contains("[cell aborted]"),
        "a cell past its ceiling must come back aborted with its output so far: {cell}"
    );
    Ok(())
}

/// Dies with the boot on stderr: the first cell's thirty seconds of venv and kernel start
/// reached the terminal under the TUI's frame and nowhere a surface could draw them.
#[tokio::test]
async fn a_kernel_boot_reports_its_steps_then_closes() -> Result<(), Box<dyn Error>> {
    let steps: Arc<std::sync::Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = Arc::clone(&steps);
    let registry = HostRegistry::default();
    let service = KernelService::new(KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: home(),
        session_dir: None,
        family_dir: None,
        host: Arc::new(registry),
        on_restore: None,
        on_boot: Some(Arc::new(move |step: Option<&str>| {
            if let Ok(mut steps) = seen.lock() {
                steps.push(step.map(str::to_owned));
            }
        })),
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    });
    service.prewarm().await;
    service.dispose().await;
    let steps = steps.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(
        steps.first(),
        Some(&Some("starting the kernel".to_owned())),
        "{steps:?}"
    );
    assert_eq!(steps.last(), Some(&None), "the boot closes: {steps:?}");
    Ok(())
}

/// Incident: the daemon ran the prewarm before the session's store attached, so it booted a
/// kernel with no snapshot and the first cell disposed it and booted a second.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn a_prewarmed_kernel_is_the_one_the_first_cell_runs_on() -> Result<(), Box<dyn Error>> {
    let root = crate::scratch::Scratch::new("yi-prewarm-attach")?;
    let provider = Arc::new(ProviderStream::new(None));
    let mut session = session(Arc::clone(&provider));
    let mut events = session.subscribe();
    let sessions = root.join("sessions");
    let _host = yi_runtime::attach_runtime(
        &mut session,
        yi_runtime::RuntimeWiring {
            lsp: None,
            kernel_prewarm: true,
            sessions_dir: Some(sessions.clone()),
            home: home(),
            ..crate::wiring::root_wiring(provider, &root)
        },
    );
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let store =
        JsonlRepo::new(sessions, root.display().to_string()).create(CreateOptions::default())?;
    session.attach_store(store)?;
    let service = session
        .kernel_service()
        .ok_or("the wiring installs a kernel")?;
    let mut boots = 0;
    let mut count = |events: &mut tokio::sync::broadcast::Receiver<AgentEvent>| {
        while let Ok(event) = events.try_recv() {
            if let AgentEvent::Wait {
                wait: Some(yi_types::event::Wait::KernelBoot { step }),
            } = event
                && step == "starting the kernel"
            {
                boots += 1;
            }
        }
        boots
    };
    let mut prewarmed = 0;
    for _ in 0..200 {
        prewarmed = count(&mut events);
        if prewarmed > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(prewarmed, 1, "the store's attach must start the prewarm");
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let output = service.execute_user_cell("print('ran')", &cancelled).await;
    service.dispose().await;
    let text = yi_types::message::join_text(&output.result.content, "\n");
    assert!(text.contains("ran"), "{text}");
    assert_eq!(
        count(&mut events),
        1,
        "the first cell must run on the prewarmed kernel"
    );
    Ok(())
}

/// The cell a reclaim placeholder names for an aged image puts the picture back when run as
/// the model would; the kernel attaches by a path relative to a cwd that is not the host's.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn the_cell_a_reclaimed_image_names_attaches_the_image_again() -> Result<(), Box<dyn Error>> {
    let dir = crate::scratch::Scratch::new("yi-image-reclaim")?;
    let name = "plot \"reclaimed\".png";
    let path = dir.join(name);
    let mut script = Vec::new();
    for turn in 0..10 {
        let code = match turn {
            0 => format!(
                "import os\nfrom PIL import Image\nfrom attach_image import run as attach_image\nos.chdir({:?})\nImage.new('RGB', (4, 4)).save({name:?})\nprint(await attach_image({name:?}))",
                dir.display().to_string()
            ),
            1..=3 => format!("print(await attach_image({name:?}))"),
            _ => "print('plot drift\\n' * 200)".to_owned(),
        };
        let arguments = serde_json::json!({"code": code})
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut reply = faux_assistant_message(
            vec![faux_tool_call(
                &format!("reclaim-{turn}"),
                "ipython",
                arguments,
            )],
            StopReason::ToolUse,
        );
        if let yi_types::message::AgentMessage::Assistant { usage, .. } = &mut reply {
            usage.input = 1_000;
        }
        script.push(reply);
    }
    script.push(faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    ));
    let price = |value| serde_json::Number::from_f64(value).ok_or("invalid price");
    let mut model = faux_model(128_000);
    model.cost.input = price(5.0)?;
    model.cost.cache_read = price(0.5)?;
    model.cost.cache_write = price(6.25)?;
    let service = bare_service(None);
    let open =
        |replies: Vec<yi_types::message::AgentMessage>, store| -> Result<_, Box<dyn Error>> {
            let provider = Arc::new(ProviderStream::new(None));
            provider.queue_faux(replies);
            let mut session = AgentSession::new(
                SessionConfig {
                    system_prompt: "sys".to_owned(),
                    model: model.clone(),
                    thinking_level: None,
                    tool_execution: ExecutionMode::Sequential,
                },
                provider,
            );
            session.attach_store(store)?;
            let mut tools = yi_tools::builtin_tools();
            tools.push(ipython_tool(Arc::clone(&service), None));
            session.use_tools(tools, dir.to_path_buf(), None);
            Ok(session)
        };
    let mut repo = JsonlRepo::new(dir.join("sessions"), dir.display().to_string());
    let store = repo.create(CreateOptions {
        id: Some("reclaim-image".to_owned()),
        ..CreateOptions::default()
    })?;
    let first = open(script, Arc::clone(&store))?;
    first.prompt("plot the drift")?;
    first.wait_idle().await;
    let file = yi_session::lock_session(&store)
        .file_path()
        .cloned()
        .ok_or("no session file")?;
    drop((first, store));
    // Incident: the loop stamps each reply with the real clock, so a scripted stamp cannot lapse
    // the cache; the lapse a reclaim cut waits for is a resume six minutes after the last reply.
    let mut aged = String::new();
    for line in std::fs::read_to_string(&file)?.lines() {
        let mut row: serde_json::Value = serde_json::from_str(line)?;
        if row["message"]["role"] == "assistant" {
            let at = row["message"]["timestamp"].as_u64().unwrap_or(0);
            row["message"]["timestamp"] = at.saturating_sub(6 * 60_000).into();
        }
        aged.push_str(&serde_json::to_string(&row)?);
        aged.push('\n');
    }
    std::fs::write(&file, aged)?;
    let session = open(
        vec![faux_assistant_message(
            vec![faux_text("done")],
            StopReason::Stop,
        )],
        repo.open("reclaim-image")?,
    )?;
    session.prompt("go on")?;
    session.wait_idle().await;

    let shown = (session.history_handle())();
    let placeholder = shown
        .iter()
        .map(yi_types::message::AgentMessage::plain_text)
        .find(|text| text.starts_with("[reclaimed:") && text.contains("attach_image"))
        .ok_or("no image reclaim placeholder")?;
    let cell = placeholder
        .split("get it: ")
        .nth(1)
        .and_then(|tail| tail.split("; text:").next())
        .ok_or("no cell in the placeholder")?
        .to_owned();
    let (cell_service, cell) = (Arc::clone(&service), cell);
    let back = tokio::task::spawn_blocking(move || {
        let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
        yi_tools::KernelBridge::execute_cell(cell_service.as_ref(), &cell, "", &cancelled, None)
    })
    .await
    .map_err(|error| error.to_string())??
    .result;
    service.dispose().await;
    assert_eq!(
        back.status,
        yi_types::kernel::ExecuteStatus::Ok,
        "{:?}",
        back.error
    );
    let [attachment] = back.attachments.as_slice() else {
        return Err(format!("{} {:?}", back.stderr, back.error).into());
    };
    assert_eq!(
        yi_types::image::image_defect(&attachment.mime_type, &attachment.data),
        None
    );
    let back = attachment
        .path
        .as_deref()
        .ok_or("the re-attach names no path")?;
    assert_eq!(std::fs::canonicalize(back)?, std::fs::canonicalize(&path)?);
    Ok(())
}

/// A cell that prints, waits and prints again reaches clients in two pieces before its result,
/// not as one block when it ends (#2286).
#[tokio::test]
async fn a_running_cell_streams_its_output_before_its_result() -> Result<(), Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    let mut call_args = serde_json::Map::new();
    call_args.insert(
        "code".to_owned(),
        serde_json::json!(
            "import sys, time\nprint('first', flush=True)\ntime.sleep(0.5)\nprint('second', flush=True)\nprint('oops', file=sys.stderr, flush=True)"
        ),
    );
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "ipython", call_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut session = session(provider);
    let service = bare_service(None);
    service.attach_events(session.events_sender());
    let mut tools = yi_tools::builtin_tools();
    tools.push(ipython_tool(Arc::clone(&service), None));
    session.use_tools(tools, std::env::temp_dir(), None);

    let mut events = session.subscribe();
    session.prompt("run some python")?;
    session.wait_idle().await;
    service.dispose().await;

    let mut order = Vec::new();
    while let Ok(event) = events.try_recv() {
        match event {
            AgentEvent::ToolExecutionUpdate {
                tool_call_id,
                partial_result,
                ..
            } => {
                assert_eq!(tool_call_id, "call-1");
                for content in partial_result.content {
                    if let yi_types::message::Content::Text { text, .. } = content {
                        order.push(format!(
                            "update:{}:{text}",
                            partial_result.details["stream"]
                        ));
                    }
                }
            }
            AgentEvent::ToolExecutionEnd { .. } => order.push("end".to_owned()),
            _ => {}
        }
    }
    let at = |needle: &str| order.iter().position(|row| row.contains(needle));
    let end = at("end").ok_or("no tool end")?;
    let first = at("first").ok_or_else(|| format!("no live 'first': {order:?}"))?;
    let second = at("second").ok_or_else(|| format!("no live 'second': {order:?}"))?;
    assert!(first < second && second < end, "{order:?}");
    assert!(
        order.iter().any(|row| row == "update:\"stderr\":oops\n"),
        "{order:?}"
    );
    Ok(())
}
