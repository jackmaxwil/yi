use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use yi_types::secret::Custody;

#[test]
fn the_broker_injects_the_header_and_binds_the_path() -> Result<(), Box<dyn std::error::Error>> {
    let upstream = TcpListener::bind("127.0.0.1:0")?;
    let address = upstream.local_addr()?;
    let seen = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&seen);
    let server = crate::threads::spawn(move || {
        let Ok((mut stream, _)) = upstream.accept() else {
            return;
        };
        let mut bytes = [0_u8; 8192];
        if let Ok(count) = stream.read(&mut bytes)
            && let Ok(mut seen) = captured.lock()
        {
            *seen = String::from_utf8_lossy(&bytes[..count]).into_owned();
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
    });
    let home = std::env::temp_dir().join(format!("yi-secret-wire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".yi"))?;
    let (audit, full) = (home.join(".yi/secrets.audit.jsonl"), 16 * 1024 * 1024 + 1);
    std::fs::File::create(&audit)?.set_len(full)?;
    let broker = crate::yi_bin::secret_broker(&home)?;
    broker.put("github.token", "ghp-secret-value-12345")?;
    broker.grant_scoped(
        "github.token",
        Custody::Wire,
        Some(format!("http://{address}")),
        Some("Authorization: token {}".to_owned()),
        Some("GET".to_owned()),
        Some("/v1/".to_owned()),
    )?;
    let rewritten = broker.rewrite_command(&format!("curl -s http://{address}/v1/user"))?;
    assert!(!rewritten.contains("ghp-secret-value-12345"));
    eprintln!("rewritten: {rewritten}");
    let output = yi_tools::command("bash")
        .arg("-c")
        .arg(&rewritten)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok");
    let denied = yi_tools::command("bash")
        .arg("-c")
        .arg(rewritten.replace("/v1/user", "/v2/user"))
        .output()?;
    assert!(String::from_utf8_lossy(&denied.stdout).contains("path not granted"));
    server.join().map_err(|_| "upstream thread failed")?;
    let seen = seen.lock().map_err(|_| "capture poisoned")?;
    assert!(
        seen.contains("Authorization: token ghp-secret-value-12345"),
        "{seen}"
    );
    let named = home.join(".yi/secrets.broker.json");
    assert!(
        !named.exists(),
        "a value that dies with the chat is named on disk"
    );
    let old = std::fs::metadata(home.join(".yi/secrets.audit.jsonl.1"))?;
    assert_eq!(old.len(), full, "the full log was not set aside");
    let audit = std::fs::read_to_string(audit)?;
    assert!(!audit.contains("ghp-secret-value-12345"));
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
