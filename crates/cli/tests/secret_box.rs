use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::Duration;

use yi_types::secret::Custody;

pub(crate) const LIMIT: Duration = Duration::from_secs(60);

pub(crate) fn never() -> yi_tools::CancelFlag {
    std::sync::Arc::new(|| false)
}

/// The process id a command wrote to `file` as its first act.
pub(crate) fn pid_in(file: &std::path::Path) -> Result<String, Box<dyn std::error::Error>> {
    let begun = std::time::Instant::now();
    loop {
        match std::fs::read_to_string(file) {
            Ok(pid) if pid.ends_with('\n') => return Ok(pid.trim().to_owned()),
            _ if begun.elapsed() > LIMIT => return Err("the command never started".into()),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

pub(crate) fn gone(pid: &str) -> Result<(), Box<dyn std::error::Error>> {
    let begun = std::time::Instant::now();
    while crate::serve_signals::alive(pid) {
        if begun.elapsed() > Duration::from_secs(10) {
            crate::serve_signals::signal(pid, "KILL")?;
            return Err("the command that holds a secret still runs".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Dies with a command that holds a secret running on for ever after its Yi was killed: nobody
/// else knows of it, since only the helper saw it start.
#[test]
fn a_helper_whose_yi_is_gone_ends_its_command() -> Result<(), Box<dyn std::error::Error>> {
    let home = crate::scratch::Scratch::new("yi-secret-orphan")?;
    let mut helper = crate::yi_bin::yi_command(&home)
        .arg("__broker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = helper.stdin.take().ok_or("no stdin")?;
    let stdout = helper.stdout.take().ok_or("no stdout")?;
    let _helper = crate::reaped::Reaped(helper);
    let command = "echo $$ > pid; exec sleep 300";
    // Linux's sandbox lets a command make no new file in the home itself.
    let work = home.join("work");
    std::fs::create_dir(&work)?;
    let spawn =
        serde_json::json!({"op": "spawn", "command": command, "cwd": work.as_os_str().to_str()});
    writeln!(stdin, "{spawn}")?;
    let pid = pid_in(&work.join("pid"))?;
    drop(stdin);
    gone(&pid)?;
    let said: Vec<_> = BufReader::new(stdout).lines().collect();
    assert!(!said.is_empty(), "the helper never started");
    Ok(())
}

#[test]
fn the_broker_fills_a_box_secret_and_masks_the_output() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-box-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let broker = crate::yi_bin::secret_broker(&home)?;
    broker.put("db.pass", "s3cr3t-value-12345")?;
    broker.grant("db.pass", Custody::Box, None, None)?;
    let output = broker.spawn_command("printf '%s' {{secret:db.pass}}", &home, LIMIT, &never())?;
    assert_eq!(output.status, 0);
    assert_eq!(output.stdout, "{{secret:db.pass}}");
    // The mask turns the filled value back into its placeholder, so a byte count is the proof the
    // child received the 30-byte value and not the 18-byte placeholder text.
    broker.put("db.long", "s3cr3t-value-12345-and-more-xx")?;
    broker.grant("db.long", Custody::Box, None, None)?;
    let received = broker.spawn_command(
        "printf '%s' {{secret:db.long}} | wc -c",
        &home,
        LIMIT,
        &never(),
    )?;
    assert_eq!(received.stdout.trim(), "30");
    assert!(
        broker
            .spawn_command("printf '%s' {{secret:missing}}", &home, LIMIT, &never())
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
            .spawn_command(
                "printf '%s' {{secret:github.token}}",
                &home,
                LIMIT,
                &never()
            )
            .is_err()
    );
    let audit = std::fs::read_to_string(home.join(".yi/secrets.audit.jsonl"))?;
    assert!(!audit.contains("s3cr3t-value-12345"));
    drop(broker);
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
