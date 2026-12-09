use yi_types::secret::Custody;

#[test]
fn persistence_uses_stdin_and_never_puts_the_value_in_argv()
-> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let fake = home.join("fake-security");
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/argv.log\"\ncat > \"$HOME/stdin.log\"\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700))?;
    }
    let broker = crate::yi_bin::secret_broker(&home)?;
    broker.put("db.pass", "s3cr3t-value-12345")?;
    broker.grant("db.pass", Custody::Box, None, None)?;
    broker.set_security_cli(&fake)?;
    broker.keep("db.pass")?;
    let argv = std::fs::read_to_string(home.join("argv.log"))?;
    assert!(!argv.contains("s3cr3t-value-12345"));
    assert!(argv.contains("-T"));
    let stdin = std::fs::read_to_string(home.join("stdin.log"))?;
    assert_eq!(stdin, "s3cr3t-value-12345");
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
