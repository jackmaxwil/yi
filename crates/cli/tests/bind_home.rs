//! `yi bind` and bare `yi`'s console: a checkout bound to another machine never opens on this
//! one, and an unbound one opens here as before.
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
            .stdin(Stdio::null())
            .output()
    };
    let refused = console(&bound)?;
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("this checkout's home is forge") && stderr.contains("yi bind local"),
        "{stderr}"
    );
    let opened = console(&unbound)?;
    let stderr = String::from_utf8_lossy(&opened.stderr);
    assert!(!stderr.contains("home is"), "{stderr}");
    assert_eq!(opened.status.code(), Some(0), "{stderr}");
    Ok(())
}
