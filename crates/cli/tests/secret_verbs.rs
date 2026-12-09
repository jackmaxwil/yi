use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::yi_bin::yi_command;

fn script(home: &Path, body: &str) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let path = home.join("fake-security");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

#[test]
fn add_takes_the_value_on_stdin_and_prints_none_of_it() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let fake = script(&home, "cat > \"$HOME/kept\"")?;
    let mut child = yi_command(&home)
        .env("YI_SECURITY_CLI", &fake)
        .args(["secret", "add", "db.pass"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(b"s3cr3t-value")?;
    let output = child.wait_with_output()?;
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{said}");
    assert!(!said.contains("s3cr3t-value"), "{said}");
    assert!(said.contains("db.pass"), "{said}");
    assert_eq!(std::fs::read_to_string(home.join("kept"))?, "s3cr3t-value");
    let listed = yi_command(&home).args(["secret", "list"]).output()?;
    let rows = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(rows.contains("db.pass"), "{rows}");
    assert!(!rows.contains("s3cr3t-value"), "{rows}");
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}

#[test]
fn list_names_the_host_and_rm_drops_the_entry() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-rm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    yi_runtime::secret::remember(
        &home,
        "github.token",
        Some("api.github.com".to_owned()),
        Some("Authorization: token {}".to_owned()),
    )?;
    let listed = yi_command(&home).args(["secret", "list"]).output()?;
    let said = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(listed.status.success(), "{said}");
    assert!(said.contains("github.token"), "{said}");
    assert!(said.contains("api.github.com"), "{said}");
    let fake = script(
        &home,
        "printf 'The specified item could not be found in the keychain.\\n' >&2\nexit 1",
    )?;
    let removed = yi_command(&home)
        .env("YI_SECURITY_CLI", &fake)
        .args(["secret", "rm", "github.token"])
        .output()?;
    assert!(
        removed.status.success(),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let after = yi_command(&home).args(["secret", "list"]).output()?;
    let rows = String::from_utf8_lossy(&after.stdout).into_owned();
    assert!(!rows.contains("github.token"), "{rows}");
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
