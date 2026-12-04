//! `yi login fireworks` through the real binary, offline: the provider list names it, and a pasted
//! key lands in the store the model lookup reads.

use std::error::Error;
use std::io::Write;
use std::process::Stdio;

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn the_login_list_names_fireworks_and_a_piped_key_reaches_the_store() -> TestResult {
    let scratch = Scratch::new("fireworks-login")?;
    let home = scratch.home()?;

    let listed = yi_command(&home).args(["login", "--list"]).output()?;
    let ids = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.status.success(),
        "{}",
        String::from_utf8_lossy(&listed.stderr)
    );
    assert!(
        ids.lines().any(|id| id == "fireworks"),
        "yi login --list does not name fireworks:\n{ids}"
    );

    let mut child = yi_command(&home)
        .args(["login", "fireworks"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .as_mut()
        .ok_or("the login prompt has no stdin")?
        .write_all(b"fw_offline_test_key\n")?;
    let done = child.wait_with_output()?;
    assert!(
        done.status.success(),
        "yi login fireworks failed: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    let stored = home.join(".yi/providers/tokens/fireworks.json");
    assert!(
        stored.exists(),
        "the pasted key reached no credential at {}",
        stored.display()
    );
    Ok(())
}
