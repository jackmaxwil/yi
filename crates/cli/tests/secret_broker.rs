use yi_types::secret::Custody;

#[test]
fn the_broker_masks_a_stored_value_and_writes_no_value_to_disk()
-> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-broker-{}", std::process::id()));
    std::fs::create_dir_all(&home)?;
    let broker = crate::yi_bin::secret_broker(&home)?;
    broker.put("github.token", "ghp-secret-value-12345")?;
    broker.grant(
        "github.token",
        Custody::Wire,
        Some("api.github.com".to_owned()),
        Some("Authorization: token {}".to_owned()),
    )?;
    assert_eq!(
        broker.mask("echo ghp-secret-value-12345")?,
        "echo {{secret:github.token}}"
    );
    assert_eq!(broker.names()?.len(), 1);
    let named = home.join(".yi/secrets.broker.json");
    assert!(
        !named.exists(),
        "a value that dies with the chat is named on disk"
    );
    assert!(broker.grant("missing", Custody::Wire, None, None).is_err());
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}

fn lldb_find(pid: u32, needle: &str) -> Option<String> {
    let output = yi_tools::command("lldb")
        .args(["--batch", "-p"])
        .arg(pid.to_string())
        .arg("-o")
        .arg(format!("memory find -s \"{needle}\""))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

#[test]
fn a_debugger_finds_the_value_in_the_broker_and_not_in_the_agent()
-> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-debug-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let broker = crate::yi_bin::secret_broker(&home)?;
    let secret = format!("ghp-secret-value-{}", std::process::id());
    let mut owned = secret.clone();
    broker.put("github.token", &owned)?;
    owned.replace_range(.., &"0".repeat(owned.len()));
    drop(owned);
    let Some(broker_scan) = lldb_find(broker.pid()?, &secret) else {
        eprintln!("lldb could not attach to the broker; debugger check not run");
        return Ok(());
    };
    assert!(broker_scan.contains("Found"), "{broker_scan}");
    let agent_scan =
        lldb_find(std::process::id(), &secret).ok_or("lldb could not attach to the agent")?;
    assert!(!agent_scan.contains("Found"), "{agent_scan}");
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
