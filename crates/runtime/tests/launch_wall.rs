//! A wall's entries and a launch wall's reach: the parser every wall shares, and what a session
//! walled at launch does with a shell command in yolo or where no sandbox exists.

use std::path::{Path, PathBuf};

use yi_runtime::Wall;

fn profile() -> yi_tools::Sandbox {
    yi_tools::Sandbox::for_workspace(Path::new("/repo"), Path::new("/nonexistent-home"), None)
}

fn wall(words: serde_json::Value) -> Result<Wall, String> {
    Wall::from_kwargs(
        words.as_object().ok_or("not an object")?,
        Path::new("/repo"),
    )
}

/// Dies when an entry that walls nothing is taken silently: a glob or an empty path, read as
/// a literal prefix, and a URL with no scheme, which no fetched address ever starts with.
#[test]
fn an_entry_that_would_wall_nothing_is_refused_naming_why() {
    for (key, entry, said) in [
        ("deny_write", "*.env", "not globs"),
        ("deny_read", "secrets/**", "not globs"),
        ("deny_write", "a?b", "not globs"),
        ("deny_read", "", "empty"),
        ("deny_url", "example.com", "with their scheme"),
        ("deny_url", "", "with their scheme"),
        ("deny_url", "://x", "with their scheme"),
    ] {
        let refused = wall(serde_json::json!({ key: [entry] }))
            .err()
            .unwrap_or_default();
        assert!(refused.contains(said), "{key} {entry:?}: {refused}");
    }
    let kept =
        wall(serde_json::json!({"deny_write": ["app/[id]", "."], "deny_url": ["history://"]}));
    assert!(kept.is_ok(), "{kept:?}");
}

/// Dies when a wall misses an address by case: a scheme and a web host fold, a path does not.
#[test]
fn a_url_prefix_matches_its_scheme_and_host_in_any_case() -> Result<(), Box<dyn std::error::Error>>
{
    let wall =
        wall(serde_json::json!({"deny_url": ["HTTPS://Example.COM/Docs", "LOCAL://notes"]}))?;
    let check = |url: &str| -> Result<bool, Box<dyn std::error::Error>> {
        let url: yi_types::url::Url = url.parse()?;
        Ok(wall.check_url(&url, Path::new("/repo")).is_some())
    };
    assert!(check("https://example.com/Docs/a")?);
    assert!(check("HTTPS://EXAMPLE.com/Docs")?);
    assert!(
        !check("https://example.com/docs/a")?,
        "a path is case-sensitive"
    );
    assert!(check("local://notes/a.txt")?);
    assert!(
        !check("local://Notes/a.txt")?,
        "a local path is case-sensitive"
    );
    Ok(())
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
