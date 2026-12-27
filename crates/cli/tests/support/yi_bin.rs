//! Incident: 11,633 of the 11,635 checkpoint dirs under the owner's real ~/.yi belonged to test
//! runs that spawned the binary without a HOME of their own. Every spawn starts here.
use std::path::Path;
use std::process::Command;

pub const ROOMY_HOST: &str = "cpus=8 load=200";

pub fn bin() -> &'static Path {
    use std::sync::OnceLock;
    static PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
    // Incident: yi-runtime's tests get no CARGO_BIN_EXE_yi, and the checkout's target/ was empty in
    // the fixer's worker, which builds elsewhere; yi sits beside this test's own deps/ dir.
    PATH.get_or_init(|| {
        std::env::var_os("CARGO_BIN_EXE_yi").map_or_else(
            || {
                std::env::current_exe()
                    .ok()
                    .and_then(|test| Some(test.parent()?.parent()?.join("yi")))
                    .unwrap_or_default()
            },
            std::path::PathBuf::from,
        )
    })
}

/// macOS's `security` as strict as the real one, for a test that gives it something to keep.
#[allow(dead_code)]
pub const FAKE_SECURITY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/fake_security.sh"
);

pub fn secret_broker(
    home: &Path,
) -> Result<yi_runtime::secret::SecretBroker, Box<dyn std::error::Error>> {
    secret_broker_with(home, "/nonexistent/security")
}

/// A chat's broker whose keychain tool is `security`: started by a script, since it takes only a path.
pub fn secret_broker_with(
    home: &Path,
    security: &str,
) -> Result<yi_runtime::secret::SecretBroker, Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    let starts = home.join("yi-with-security");
    if !starts.exists() {
        let line = format!(
            "#!/bin/sh\nYI_SECURITY_CLI='{security}' exec '{}' \"$@\"\n",
            bin().display()
        );
        std::fs::write(&starts, line)?;
        std::fs::set_permissions(&starts, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(yi_runtime::secret::SecretBroker::spawn_with(&starts, home)?)
}

pub fn yi_command(home: &Path) -> Command {
    yi_command_at(bin(), home)
}

/// A copy of the shipped binary at another path, as an install puts it.
#[expect(
    clippy::disallowed_methods,
    reason = "the harness under test is the shipped binary; every test spawn goes through here"
)]
pub fn yi_command_at(program: &Path, home: &Path) -> Command {
    let mut command = Command::new(program);
    command.env("HOME", home);
    // Incident: a busy machine refused a test's session by its live load; only admission's own
    // test sets another reading.
    command.env(yi_types::HOST_SAMPLE_VAR, ROOMY_HOST);
    // Incident: a suite asked the owner's own keychain, which prompts on screen. A test names a fake.
    command.env("YI_SECURITY_CLI", "/nonexistent/security");
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        command.env_remove(key);
    }
    command
}

#[test]
fn yi_command_removes_every_provider_key() {
    let command = yi_command(Path::new("/nonexistent-home"));
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        assert!(
            command.get_envs().any(|(n, v)| n == key && v.is_none()),
            "{key} is not removed from a spawned yi"
        );
    }
}

/// Invariant: the binary's refusal of an unset HOME is the contract; only that test spawns bare.
#[expect(
    clippy::disallowed_methods,
    reason = "the harness under test is the shipped binary; every test spawn goes through here"
)]
#[allow(dead_code)]
pub fn yi_command_homeless() -> Command {
    let mut command = Command::new(bin());
    command.env_remove("HOME");
    command
}

#[test]
fn a_spawned_run_reads_the_home_the_harness_pins() -> Result<(), Box<dyn std::error::Error>> {
    let dir = crate::scratch::Scratch::new("yi-bin-home")?;
    let home = dir.home()?;
    let output = yi_command(&home)
        .args(["doctor", "--json"])
        .env("YI_KERNEL_PYTHON", "/nonexistent/python3")
        .output()?;
    let rows: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let detail = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == "home"))
        .and_then(|row| row["detail"].as_str())
        .map(str::to_owned);
    assert_eq!(
        detail.as_deref(),
        Some(home.display().to_string().as_str()),
        "the spawned binary must read the harness's HOME, never the developer's"
    );
    Ok(())
}

#[test]
fn a_spawned_run_drops_inherited_provider_keys() -> Result<(), Box<dyn std::error::Error>> {
    let command = yi_command(Path::new("/tmp/yi-bin-keys"));
    for (_, key) in yi_types::PROVIDER_KEY_VARS {
        let value = command
            .get_envs()
            .find_map(|(name, value)| (*name == *key).then_some(value))
            .ok_or("provider key is not configured")?;
        assert!(value.is_none(), "{key} must be removed");
    }
    Ok(())
}
