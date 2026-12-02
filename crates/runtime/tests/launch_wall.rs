//! What a session walled at launch does with a shell command in yolo or where no sandbox exists.

use std::path::{Path, PathBuf};

use yi_runtime::Wall;

fn profile() -> yi_tools::Sandbox {
    yi_tools::Sandbox::for_workspace(Path::new("/repo"), Path::new("/nonexistent-home"), None)
}

/// Dies when a launch wall lets `--yolo` run a shell command unconfined: with a sandbox it
/// stays contained, with none it is refused unrun, and a child under it inherits both.
#[test]
fn a_launch_wall_binds_yolo_and_refuses_where_no_sandbox_exists() {
    use yi_runtime::permission::{Containment, PermissionBroker};
    let wall = Wall {
        deny_read: vec![PathBuf::from("/repo/secrets")],
        ..Wall::default()
    };
    let broker = |launch: &Wall, sandbox| {
        let (events, _) = tokio::sync::broadcast::channel(1);
        let mode = yi_runtime::PermissionMode::Yolo;
        PermissionBroker::new(mode, PathBuf::from("/repo"), Vec::new(), None, events)
            .with_sandbox(sandbox)
            .with_launch_wall(launch)
    };
    let args = serde_json::json!({"command": "cat secrets/key.txt"});
    let args = args.as_object().cloned().unwrap_or_default();
    let run = |holder: &PermissionBroker| {
        let outcome = holder.decide_call("bash", yi_tools::ToolKind::Exec, true, "c1", &args, None);
        let contained = matches!(outcome.containment, Containment::Contained { .. });
        (
            outcome.allowed,
            contained,
            outcome.reason.contains("walled at launch"),
        )
    };
    let bare = broker(&wall, None);
    let child = bare.for_child(&Wall::default(), Path::new("/repo"));
    assert_eq!(run(&bare), (false, false, true));
    assert_eq!(run(&child), (false, false, true));
    assert_eq!(run(&broker(&wall, Some(profile()))), (true, true, false));
    let open = broker(&Wall::default(), None);
    assert_eq!(run(&open), (true, false, false));
    let armed = |holder: &PermissionBroker| {
        yi_runtime::tools::refuse_armed("make test", false, Some(holder), "c2")
    };
    assert!(
        armed(&broker(&wall, Some(profile()))).is_some(),
        "a later host run passed"
    );
    assert!(armed(&bare).is_some(), "a later run with no sandbox passed");
    assert!(armed(&open).is_none());
}
