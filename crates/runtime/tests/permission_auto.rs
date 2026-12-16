use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_runtime::kernel_tools::ipython_tool;
use yi_runtime::permission::PermissionBroker;
use yi_runtime::{HostRegistry, KernelService, KernelServiceOptions, PermissionMode};

type TestResult = Result<(), Box<dyn Error>>;

fn tool(cwd: &std::path::Path, sandbox: Option<yi_tools::Sandbox>) -> Arc<dyn yi_tools::Tool> {
    let service = KernelService::new(KernelServiceOptions {
        cwd: cwd.to_path_buf(),
        home: cwd.join("home"),
        session_dir: None,
        family_dir: None,
        host: Arc::new(HostRegistry::default()),
        on_restore: None,
        on_boot: None,
        sandbox,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    });
    ipython_tool(Arc::new(service), None)
}

/// Whether an Auto broker with nobody to ask lets the cell run, judged as the tool seam judges it.
fn runs(tool: &Arc<dyn yi_tools::Tool>, cwd: &std::path::Path, code: &str) -> bool {
    let broker = PermissionBroker::new(
        PermissionMode::Auto,
        cwd.to_path_buf(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    );
    let mut args = Map::new();
    args.insert("code".to_owned(), Value::String(code.to_owned()));
    let (kind, irreversible) = (tool.kind(), tool.irreversible(&args));
    (broker.decide_call(tool.name(), kind, irreversible, "c1", &args, None)).allowed
}

/// Off macOS nothing contains the kernel, so a Python cell has the user's whole reach: auto asks
/// before it (headless, that is a refusal), while a shell cell keeps the bash verdict.
#[test]
fn auto_asks_before_an_uncontained_python_cell() -> TestResult {
    let cwd = PathBuf::from("/home/user/project");
    let uncontained = tool(&cwd, None);
    assert!(
        !runs(&uncontained, &cwd, "print(1)"),
        "an uncontained cell ran"
    );
    assert!(
        runs(&uncontained, &cwd, "%%bash\nls"),
        "a read-only shell cell asked"
    );
    assert!(
        !runs(&uncontained, &cwd, "%%bash\nrm -rf target"),
        "an rm cell ran"
    );
    Ok(())
}

/// Seatbelt is part of every supported macOS, so a missing one fails here instead of passing.
#[cfg(target_os = "macos")]
#[test]
fn auto_runs_a_contained_python_cell() -> TestResult {
    crate::kernel_sandbox::seatbelt()?;
    let cwd = PathBuf::from("/home/user/project");
    let home = cwd.join("home");
    let contained = tool(
        &cwd,
        Some(yi_tools::Sandbox::for_workspace(&cwd, &home, None)),
    );
    assert!(runs(&contained, &cwd, "print(1)"), "a contained cell asked");
    assert!(
        !runs(&contained, &cwd, "%%bash\nrm -rf target"),
        "an rm cell ran"
    );
    Ok(())
}

/// Dies with a session store named through a link judged by that spelling only: a walled
/// session's child and grandchild under yolo write the store's resolved path, its own journal.
#[test]
fn no_descendant_writes_a_linked_session_store_by_its_resolved_path() -> TestResult {
    let root = std::env::temp_dir().join(format!("yi-linked-store-{}", std::process::id()));
    std::fs::create_dir_all(root.join("real"))?;
    let _ = std::fs::remove_file(root.join("link"));
    std::os::unix::fs::symlink(root.join("real"), root.join("link"))?;
    let broker = PermissionBroker::new(
        PermissionMode::Yolo,
        root.clone(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    )
    .with_session_store(&root.join("link"));
    let mut words = Map::new();
    words.insert("deny_read".to_owned(), Value::from(vec![".env"]));
    let wall = yi_runtime::Wall::from_kwargs(&words, &root)?;
    let child = broker.for_child(&wall, &root);
    let grandchild = child.for_child(&yi_runtime::Wall::default(), &root);
    let real = std::fs::canonicalize(root.join("real"))?.join("s.jsonl");
    for (who, holder) in [
        ("root", &broker),
        ("child", &child),
        ("grandchild", &grandchild),
    ] {
        for path in [&real, &root.join("link/s.jsonl")] {
            let mut args = Map::new();
            args.insert("path".to_owned(), Value::String(path.display().to_string()));
            args.insert("content".to_owned(), Value::String("x".to_owned()));
            let kind = yi_tools::ToolKind::Write;
            let outcome = holder.decide_call("write", kind, false, "c1", &args, None);
            assert!(!outcome.allowed, "{who} may write {}", path.display());
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// Yolo never asks an asker, even with a sandbox attached, and lets unparsed network commands run.
#[test]
fn yolo_never_asks_and_runs_mixed_network_commands_uncontained() -> TestResult {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    let asker: yi_runtime::Asker = Arc::new(move |_ask: &yi_runtime::PermissionAsk<'_>| {
        counter.fetch_add(1, Ordering::SeqCst);
        yi_runtime::AskOutcome::Reject
    });
    let (events, mut heard) = tokio::sync::broadcast::channel(16);
    let cwd = PathBuf::from("/tmp");
    let broker = PermissionBroker::new(
        PermissionMode::Yolo,
        cwd.clone(),
        Vec::new(),
        Some(asker),
        events,
    )
    .with_sandbox(Some(yi_tools::Sandbox::for_workspace(
        &cwd,
        &cwd.join("home"),
        None,
    )));
    for command in [
        "ls ~/.yi",
        "python3 - <<'PY'\nprint(1)\nPY",
        "curl -sS https://example.com | head -3",
        "python3 -c \"import socket; socket.create_connection(('1.1.1.1', 80))\"",
    ] {
        let mut args = Map::new();
        args.insert("command".to_owned(), Value::String(command.to_owned()));
        let outcome =
            broker.decide_call("bash", yi_tools::ToolKind::Exec, false, "c1", &args, None);
        assert!(outcome.allowed, "{command}: {}", outcome.reason);
    }
    let ask = yi_runtime::PermissionAsk {
        title: "plan",
        description: "accept the plan",
        patch: None,
        changes: &[],
        grants: &[],
        tool_call_id: None,
        stop: None,
        agent: None,
    };
    let (outcome, classified) = broker.confirm_judged(&ask, None);
    assert_eq!(outcome, yi_runtime::AskOutcome::AllowOnce);
    assert!(!classified);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    while let Ok(event) = heard.try_recv() {
        assert!(
            !matches!(
                event,
                yi_types::event::AgentEvent::PermissionRequested { .. }
            ),
            "yolo emitted a permission request"
        );
    }
    Ok(())
}

/// Auto with no classifier refuses a confirmation and never asks the person.
#[test]
fn auto_refuses_an_unjudged_confirmation_without_asking() {
    let asker: yi_runtime::Asker =
        Arc::new(|_ask: &yi_runtime::PermissionAsk<'_>| yi_runtime::AskOutcome::AllowOnce);
    let (events, _heard) = tokio::sync::broadcast::channel(16);
    let cwd = PathBuf::from("/tmp");
    let broker = PermissionBroker::new(PermissionMode::Auto, cwd, Vec::new(), Some(asker), events);
    let ask = yi_runtime::PermissionAsk {
        title: "plan",
        description: "accept the plan",
        patch: None,
        changes: &[],
        grants: &[],
        tool_call_id: None,
        stop: None,
        agent: None,
    };
    let (outcome, _classified) = broker.confirm_judged(&ask, None);
    assert_eq!(outcome, yi_runtime::AskOutcome::Reject);
}
