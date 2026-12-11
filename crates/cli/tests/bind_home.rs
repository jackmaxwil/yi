//! `yi bind` and bare `yi`'s console: a checkout bound to a machine that cannot be reached never
//! opens on this one, and an unbound one opens here as before.
use std::error::Error;
use std::process::Stdio;

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn a_console_in_a_checkout_bound_elsewhere_refuses_and_an_unbound_one_opens() -> TestResult {
    let dir = Scratch::new("yi-bind-console")?;
    let home = dir.home()?;
    let (bound, unbound) = (dir.join("bound"), dir.join("unbound"));
    for repo in [&bound, &unbound] {
        let init = yi_tools::keyless_command("git")
            .args(["init", "-q"])
            .arg(repo)
            .status()?;
        assert!(init.success());
    }
    let tools = dir.join("bin");
    std::fs::create_dir_all(&tools)?;
    let refused = "ssh: Could not resolve hostname forge: nodename nor servname provided";
    let ssh = tools.join("ssh");
    std::fs::write(&ssh, format!("#!/bin/sh\necho '{refused}' >&2\nexit 255\n"))?;
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let keys = dir.join("quit.keys");
    std::fs::write(&keys, "quit\n")?;
    let bind = yi_command(&home)
        .args(["bind", "forge"])
        .current_dir(&bound)
        .output()?;
    assert!(
        bind.status.success(),
        "{}",
        String::from_utf8_lossy(&bind.stderr)
    );
    let console = |cwd: &std::path::Path| {
        yi_command(&home)
            .args(["console", "--headless", "--deadline", "20", "--keys"])
            .arg(&keys)
            .current_dir(cwd)
            .env("PATH", &path)
            .stdin(Stdio::null())
            .output()
    };
    let unreached = console(&bound)?;
    let stderr = String::from_utf8_lossy(&unreached.stderr);
    assert_eq!(unreached.status.code(), Some(2), "{stderr}");
    let named = format!(
        "forge is not reachable ({refused} (link exit status: 255)), and nothing was started here; yi --on local opens this machine's daemon"
    );
    assert!(stderr.contains(&named), "{stderr}");
    let opened = console(&unbound)?;
    let stderr = String::from_utf8_lossy(&opened.stderr);
    assert!(!stderr.contains("not reachable"), "{stderr}");
    assert_eq!(opened.status.code(), Some(0), "{stderr}");
    Ok(())
}
