use yi_types::secret::Custody;

#[test]
fn the_broker_fills_a_box_secret_and_masks_the_output() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-box-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let broker = crate::yi_bin::secret_broker(&home)?;
    broker.put("db.pass", "s3cr3t-value-12345")?;
    broker.grant("db.pass", Custody::Box, None, None)?;
    let output = broker.spawn_command("printf '%s' {{secret:db.pass}}", &home)?;
    assert_eq!(output.status, 0);
    assert_eq!(output.stdout, "{{secret:db.pass}}");
    // The mask turns the filled value back into its placeholder, so a byte count is the proof the
    // child received the 30-byte value and not the 18-byte placeholder text.
    broker.put("db.long", "s3cr3t-value-12345-and-more-xx")?;
    broker.grant("db.long", Custody::Box, None, None)?;
    let received = broker.spawn_command("printf '%s' {{secret:db.long}} | wc -c", &home)?;
    assert_eq!(received.stdout.trim(), "30");
    assert!(
        broker
            .spawn_command("printf '%s' {{secret:missing}}", &home)
            .is_err()
    );
    broker.put("github.token", "ghp-secret-value-12345")?;
    broker.grant(
        "github.token",
        Custody::Wire,
        Some("api.github.com".to_owned()),
        Some("Authorization: token {}".to_owned()),
    )?;
    assert!(
        broker
            .spawn_command("printf '%s' {{secret:github.token}}", &home)
            .is_err()
    );
    let audit = std::fs::read_to_string(home.join(".yi/secrets.audit.jsonl"))?;
    assert!(!audit.contains("s3cr3t-value-12345"));
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
