use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value, json};
use yi_runtime::permission::{Containment, PermissionBroker};
use yi_runtime::{AskOutcome, Asker, PermissionMode, ToolAdapter, Wall};
use yi_tools::ToolKind;

type TestResult = Result<(), Box<dyn Error>>;

/// Invariant: stands in for `bash`, `ipython` and a tool that arms a command, and runs nothing, so
/// a gate that breaks lets a deletion of the real home reach a counter and no shell.
struct Inert {
    name: &'static str,
    arms: bool,
    reached: Arc<AtomicUsize>,
}

impl yi_tools::Tool for Inert {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "runs nothing"
    }
    fn schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Exec
    }
    fn arms(&self, input: &Map<String, Value>) -> Vec<String> {
        let armed = input.get("later").and_then(Value::as_str);
        (armed.filter(|_| self.arms).map(str::to_owned))
            .into_iter()
            .collect()
    }
    fn execute(&self, _: Map<String, Value>, _: &yi_tools::ToolContext) -> yi_tools::ToolOutput {
        self.reached.fetch_add(1, Ordering::SeqCst);
        yi_tools::text_output("REACHED")
    }
}

fn project() -> PathBuf {
    PathBuf::from("/nonexistent/project")
}

/// A noclip broker over a sandbox it must not use, whose asker counts any question.
fn broker(asked: &Arc<AtomicUsize>) -> Arc<PermissionBroker> {
    broker_in(PermissionMode::NoClip, asked)
}

fn broker_in(mode: PermissionMode, asked: &Arc<AtomicUsize>) -> Arc<PermissionBroker> {
    let counter = Arc::clone(asked);
    let asker: Asker = Arc::new(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        AskOutcome::AllowOnce
    });
    let sandbox = yi_tools::Sandbox::for_workspace(&project(), &project().join("home"), None);
    Arc::new(
        PermissionBroker::new(
            mode,
            project(),
            Vec::new(),
            Some(asker),
            tokio::sync::broadcast::channel(8).0,
        )
        .with_sandbox(Some(sandbox)),
    )
}

async fn call(
    tool: Arc<dyn yi_tools::Tool>,
    broker: &Arc<PermissionBroker>,
    wall: Wall,
    args: Value,
) -> String {
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let adapter =
        ToolAdapter::new(tool, project(), cancelled, Some(Arc::clone(broker))).with_wall(wall);
    let args = args.as_object().cloned().unwrap_or_default();
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let outcome = yi_loop::AgentTool::execute(&adapter, "c1", args, &signal).await;
    json!(outcome.result).to_string()
}

fn home() -> Result<String, Box<dyn Error>> {
    Ok(std::env::var("HOME")?)
}

/// Dies with an agent reading a secret Yi keeps through macOS's own tool outside yolo, or with
/// yolo refusing it, or noclip judging a cell for more than it does with `~/.ssh`.
#[tokio::test]
async fn yolo_alone_lets_an_agent_ask_the_keychain_for_what_yi_keeps() -> TestResult {
    let (asked, reached) = (Arc::default(), Arc::new(AtomicUsize::new(0)));
    let inert = |name, arms| -> Arc<dyn yi_tools::Tool> {
        Arc::new(Inert {
            name,
            arms,
            reached: Arc::clone(&reached),
        })
    };
    let read = "security find-generic-password -s yi.secret.db.pass -w";
    let modes = [
        PermissionMode::Yolo,
        PermissionMode::NoClip,
        PermissionMode::Auto,
        PermissionMode::Ask,
    ];
    for mode in modes {
        let root = broker_in(mode, &asked);
        let child = Arc::new(root.for_child(&Wall::default(), &project()));
        for holder in [&root, &child] {
            for (tool, args) in [
                (inert("bash", false), json!({"command": read})),
                (inert("todo", true), json!({"later": read})),
                (inert("ipython", false), json!({"code": format!("!{read}")})),
                (
                    inert("ipython", false),
                    json!({"code": "subprocess.run([\"security\", \"find-generic-password\", \"-s\", \"yi.secret.db.pass\", \"-w\"])"}),
                ),
            ] {
                let cell = args.get("code").is_some();
                let runs = mode == PermissionMode::Yolo || (mode == PermissionMode::NoClip && cell);
                let said = call(tool, holder, Wall::default(), args.clone()).await;
                let refused = said.contains("a value Yi keeps");
                assert_eq!(refused, !runs, "{mode:?} {args}: {said}");
            }
            let args = json!({"command": read});
            let args = args.as_object().ok_or("no args")?;
            let sent = holder.decide_client_call("bash", ToolKind::Exec, true, "c1", args, None);
            let runs = mode == PermissionMode::Yolo;
            assert_eq!(sent.allowed, runs, "{mode:?}: {}", sent.reason);
        }
    }
    let count = |of: &Arc<AtomicUsize>| of.load(Ordering::SeqCst);
    // The root and a child of each: yolo's four calls and noclip's two cells.
    assert_eq!((count(&asked), count(&reached)), (0, 12));
    Ok(())
}

/// Dies with the live path answering before the home check: a model's call, a cell, a command
/// armed for later, a client's command or a child's, each through the seam that carries it.
#[tokio::test]
async fn no_path_a_command_takes_deletes_home() -> TestResult {
    let (asked, reached) = (Arc::default(), Arc::new(AtomicUsize::new(0)));
    let root = broker(&asked);
    let child = Arc::new(root.for_child(&Wall::default(), &project()));
    let home = home()?;
    let inert = |name, arms| -> Arc<dyn yi_tools::Tool> {
        Arc::new(Inert {
            name,
            arms,
            reached: Arc::clone(&reached),
        })
    };
    let commands = [
        "rm -rf ~".to_owned(),
        "rm -rf $HOME/".to_owned(),
        "rm -rf ~/*".to_owned(),
        format!("rm -rf {home}"),
        "find ~ -delete".to_owned(),
        "cd ~ && rm -rf *".to_owned(),
    ];
    for holder in [&root, &child] {
        for command in &commands {
            let cells = [
                format!("%%bash\n{command}"),
                format!("!{command}"),
                format!("import subprocess\nsubprocess.run('{command}', shell=True)"),
                format!("rlm.bash(\"{command}\")"),
            ];
            let mut calls = vec![
                (inert("bash", false), json!({"command": command})),
                (inert("todo", true), json!({"later": command})),
            ];
            calls.extend(cells.map(|code| (inert("ipython", false), json!({"code": code}))));
            for (tool, args) in calls {
                let said = call(tool, holder, Wall::default(), args.clone()).await;
                assert!(said.contains("home folder"), "{args}: {said}");
            }
            let args = json!({"command": command});
            let args = args.as_object().ok_or("no args")?;
            let sent = holder.decide_client_call("bash", ToolKind::Exec, true, "c1", args, None);
            assert!(!sent.allowed, "{command}: {}", sent.reason);
        }
        for code in [
            "!ls\nimport shutil, pathlib\nshutil.rmtree(pathlib.Path.home())".to_owned(),
            "import shutil, pathlib\nshutil.rmtree(pathlib.Path.home())".to_owned(),
            "shutil.rmtree(os.path.expanduser('~'))".to_owned(),
            "shutil.rmtree(os.environ[\"HOME\"])".to_owned(),
            format!("subprocess.run([\"rm\", \"-rf\", \"{home}\"])"),
        ] {
            let args = json!({"code": code});
            let said = call(inert("ipython", false), holder, Wall::default(), args).await;
            assert!(said.contains("home folder"), "{code}: {said}");
        }
    }
    assert_eq!(
        reached.load(Ordering::SeqCst),
        0,
        "a deletion reached a tool"
    );
    let ordinary = "import shutil\nshutil.rmtree('build')\nshare = done / total";
    let said = call(
        inert("ipython", false),
        &root,
        Wall::default(),
        json!({"code": ordinary}),
    )
    .await;
    assert!(said.contains("REACHED"), "{said}");
    assert_eq!(asked.load(Ordering::SeqCst), 0, "noclip asked a person");
    Ok(())
}

/// Dies with the mode dropping the keys or a launch wall from the file tools. The names do not
/// exist, so an ungated read says so and shows no key.
#[tokio::test]
async fn the_file_tools_still_refuse_keys_and_walled_paths() -> TestResult {
    let broker = broker(&Arc::default());
    let read = || {
        (yi_tools::builtin_tools().into_iter())
            .find(|tool| tool.name() == "read")
            .ok_or("no read tool")
    };
    let wall = Wall {
        deny_read: vec![project().join("private")],
        ..Wall::default()
    };
    let home = home()?;
    for path in [
        format!("{home}/.ssh/yi-noclip-probe"),
        format!("{home}/.aws/yi-noclip-probe"),
        format!("{home}/.yi/providers/tokens/yi-noclip-probe"),
        format!("{home}/.yi/oauth/yi-noclip-probe"),
        format!("{home}/.yi/mcp/tokens/yi-noclip-probe"),
        format!("{home}/.yi/mcp.json"),
    ] {
        let said = call(read()?, &broker, Wall::default(), json!({"path": path})).await;
        assert!(said.contains("protected path"), "{path}: {said}");
    }
    let walled = project().join("private/notes.txt");
    let said = call(read()?, &broker, wall, json!({"path": walled})).await;
    assert!(
        said.contains("private") && said.contains("denied"),
        "{said}"
    );
    Ok(())
}

/// Dies with noclip boxing a command or asking about one: the two things the mode exists to drop.
#[test]
fn noclip_runs_outside_the_sandbox_unasked() -> TestResult {
    let asked = Arc::default();
    let broker = broker(&asked);
    for command in [
        "curl https://example.com",
        "touch /opt/x",
        "npm install",
        "rm -rf target",
    ] {
        let args = json!({"command": command});
        let args = args.as_object().ok_or("no args")?;
        let outcome = broker.decide_call("bash", ToolKind::Exec, true, "c1", args, None);
        assert!(outcome.allowed, "{command}: {}", outcome.reason);
        assert_eq!(outcome.containment, Containment::Uncontained, "{command}");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    Ok(())
}

/// Dies with a mode switch lifting a limit: a walled child running when its parent enters noclip, or
/// a root launched with a wall, ran outside the sandbox that holds it, then or after noclip ended.
#[test]
fn a_limit_a_holder_was_given_outlives_every_switch() -> TestResult {
    let wall = Wall {
        deny_write: vec![project().join("docs")],
        ..Wall::default()
    };
    let asked = Arc::default();
    let root = broker(&asked);
    root.set_mode(PermissionMode::Auto);
    let child = root.for_child(&wall, &project());
    let sandbox = yi_tools::Sandbox::for_workspace(&project(), &project().join("home"), None);
    let launched = PermissionBroker::new(
        PermissionMode::Auto,
        project(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    )
    .with_sandbox(Some(sandbox))
    .with_wall(&wall);
    let args = json!({"command": "make"});
    let args = args.as_object().ok_or("no args")?;
    let held = |broker: &PermissionBroker| {
        let judged = broker.decide_call("bash", ToolKind::Exec, true, "c1", args, None);
        judged.allowed && judged.containment != Containment::Uncontained
    };
    for mode in [
        PermissionMode::Auto,
        PermissionMode::NoClip,
        PermissionMode::Auto,
    ] {
        root.set_mode(mode);
        launched.set_mode(mode);
        assert_eq!(child.mode(), mode, "the family shares one mode");
        assert!(held(&child), "{mode:?}: the child left its wall");
        assert!(held(&launched), "{mode:?}: the root left its wall");
        assert_eq!(held(&root), mode == PermissionMode::Auto, "{mode:?}");
        let armed = yi_runtime::tools::refuse_armed("make", false, Some(&child), "c1");
        assert!(
            armed.is_some(),
            "{mode:?}: an armed command ran on the host"
        );
    }
    root.set_mode(PermissionMode::NoClip);
    launched.set_mode(PermissionMode::NoClip);
    let armed = yi_runtime::tools::refuse_armed("make", false, Some(&launched), "c1");
    assert!(armed.is_some(), "a walled root armed a command on the host");
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    Ok(())
}

/// Dies with a file choosing the mode: a session whose workspace is the home folder may write
/// `~/.yi/config.json`, so only the flag or `/permissions` a person types selects noclip.
#[test]
fn no_config_file_selects_noclip() -> TestResult {
    let mode = |name: &str| format!(r#"{{"permissions": {{"mode": "{name}"}}}}"#);
    yi_types::config::parse(&mode("auto"))?;
    let refused = yi_types::config::parse(&mode("noclip"));
    assert!(refused.is_err(), "a config file switched noclip on");
    let row = yi_runtime::settings::current(Path::new("/nonexistent"))?
        .into_iter()
        .find(|row| row.id == "permissions.mode")
        .ok_or("no mode row")?;
    assert!(
        !format!("{:?}", row.kind).contains("noclip"),
        "{:?}",
        row.kind
    );
    Ok(())
}

/// Dies with `yi gate --noclip` answering for home or a key other than the tool call would.
#[test]
fn noclip_explains_home_and_keys_as_refused() {
    let cwd = std::path::Path::new("/tmp");
    for (command, allowed) in [
        ("rm -rf ~", false),
        ("cat ~/.ssh/id_rsa", false),
        ("curl https://example.com", true),
    ] {
        let report = yi_runtime::gate::explain(command, PermissionMode::NoClip, cwd);
        assert_eq!(report.allowed(), allowed, "{command}: {report:?}");
        assert!(!report.sandboxed, "{command}");
    }
}

/// Dies with a contained session's file tool writing where its container does not reach: the tool
/// runs on this machine, so `write` put a file anywhere the user could. The probes' folder is a file.
#[tokio::test]
async fn a_contained_session_writes_only_inside_its_folder() -> TestResult {
    let root = broker(&Arc::default());
    let child = Arc::new(root.for_child(&Wall::default(), &project()));
    let wall = Wall {
        container: Some("box".to_owned()),
        ..Wall::default()
    };
    let tool = |name: &str| {
        (yi_tools::builtin_tools().into_iter())
            .find(|tool| tool.name() == name)
            .ok_or("no such tool")
    };
    for holder in [&root, &child] {
        for path in ["/dev/null/yi-probe", "../yi-probe"] {
            let patch = format!("[{path}#0000]\nPREPEND:\n+x");
            for (name, args) in [
                ("write", json!({"path": path, "content": "x"})),
                ("edit", json!({"patch": patch})),
            ] {
                let said = call(tool(name)?, holder, wall.clone(), args).await;
                assert!(said.contains("shares with its container"), "{name}: {said}");
            }
        }
        let args = json!({"path": "docs/a.md", "content": "x"});
        let said = call(tool("write")?, holder, wall.clone(), args.clone()).await;
        assert!(!said.contains("shares with its container"), "{said}");
        let args = json!({"path": "../yi-probe", "content": "x"});
        let said = call(tool("write")?, holder, Wall::default(), args).await;
        assert!(!said.contains("shares with its container"), "{said}");
    }
    Ok(())
}

/// Dies with a worktree child's relative paths read from its parent's folder: `..` was home for the
/// child and something harmless to the check.
#[test]
fn a_childs_relative_paths_are_read_from_its_own_folder() -> TestResult {
    let root = broker(&Arc::default());
    let home = PathBuf::from(home()?);
    let child = root.for_child(&Wall::default(), &home.join("yi-noclip-lane"));
    let args = json!({"command": "rm -rf .."});
    let args = args.as_object().ok_or("no args")?;
    let judged = |broker: &PermissionBroker, tool: &str, kind, args| {
        let irreversible = kind == ToolKind::Exec;
        (broker.decide_call(tool, kind, irreversible, "c1", args, None)).allowed
    };
    assert!(
        !judged(&child, "bash", ToolKind::Exec, args),
        "the child deleted home"
    );
    assert!(
        judged(&root, "bash", ToolKind::Exec, args),
        "the parent's `..` is not home"
    );
    let key = json!({"path": "../.ssh/yi-noclip-probe"});
    let key = key.as_object().ok_or("no args")?;
    assert!(
        !judged(&child, "read", ToolKind::Read, key),
        "the child read a key"
    );
    root.set_mode(PermissionMode::Auto);
    assert!(judged(&child, "read", ToolKind::Read, key), "auto changed");
    Ok(())
}
