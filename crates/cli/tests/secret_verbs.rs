use std::io::Write;
use std::path::Path;
use std::process::Output;

use crate::yi_bin::{FAKE_SECURITY, yi_command};

pub(crate) fn add(
    home: &Path,
    name: &str,
    value: &str,
) -> Result<Output, Box<dyn std::error::Error>> {
    let mut child = yi_command(home)
        .env("YI_SECURITY_CLI", FAKE_SECURITY)
        .args(["secret", "add", name])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(value.as_bytes())?;
    Ok(child.wait_with_output()?)
}

/// Dies with a value on a command line, printed, or refused by a keychain as strict as macOS's;
/// or with the keychain asked for each value, and its person with it, to list the names.
#[test]
fn add_takes_the_value_on_stdin_and_prints_none_of_it() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let output = add(&home, "db.pass", "s3cr3t-value")?;
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{output:?}");
    assert!(!said.contains("s3cr3t"), "{said}");
    assert!(said.contains("db.pass"), "{said}");
    assert_eq!(std::fs::read_to_string(home.join("kept"))?, "s3cr3t-value");
    let listed = yi_command(&home)
        .env("YI_SECURITY_CLI", FAKE_SECURITY)
        .args(["secret", "list"])
        .output()?;
    let rows = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(rows.contains("db.pass"), "{rows}");
    assert!(!rows.contains("s3cr3t"), "{rows}");
    let calls = std::fs::read_to_string(home.join("security.calls"))?;
    assert_eq!(calls, "-i\n");
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}

/// Dies with a value too long for the tool's line cut, or its digits printed by the tool.
#[test]
fn a_value_past_the_keychains_line_is_refused_in_words() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-long-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let most = "ü".repeat(512);
    let over = add(&home, "db.pass", &format!("{most}x"))?;
    assert!(!over.status.success(), "{over:?}");
    let said = String::from_utf8_lossy(&over.stderr);
    let why = "secret: secret broker refused: a secret is at most 1024 bytes, and this one is 1025";
    assert_eq!(said.trim(), why);
    assert!(!home.join("security.calls").exists(), "the tool was asked");
    let kept = add(&home, "db.pass", &most)?;
    let digits = format!("yi-hex:{}", "c3bc".repeat(512));
    assert!(kept.status.success(), "{kept:?}");
    assert_eq!(std::fs::read_to_string(home.join("kept"))?, digits);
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
    let removed = yi_command(&home)
        .env("YI_SECURITY_CLI", FAKE_SECURITY)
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
