use crate::scratch::Scratch;

use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;
use yi_runtime::tailnet::{self, Refused, Route, Status};

type TestResult = Result<(), Box<dyn Error>>;

const FIXTURE: &str = include_str!("fixtures/tailnet/status.json");
const CHECK_BANNER: &str = "# Tailscale SSH requires an additional check.\n# To authenticate, visit: https://login.tailscale.com/a/1f2e3d4c5b6a\n";
const POLICY: &str = "tailscale: tailnet policy does not permit you to SSH to this node\nConnection closed by 100.128.102.103 port 22\n";

fn status_with(edit: impl FnOnce(&mut Value)) -> Result<Status, Box<dyn Error>> {
    let mut json: Value = serde_json::from_str(FIXTURE)?;
    edit(&mut json);
    Status::parse(&json.to_string()).ok_or_else(|| "fixture did not parse".into())
}

fn forge(json: &mut Value) -> &mut Value {
    &mut json["Peer"]["nodekey:0000000000000000000000000000000000000000000000000000000000000002"]
}

fn fake_ssh(dir: &Path, resolves: Option<&str>, script: &str) -> Result<Command, Box<dyn Error>> {
    let path = dir.join("ssh.sh");
    let config = resolves.map_or("exit 1".to_owned(), |host| {
        format!("echo 'hostname {host}'; exit 0")
    });
    std::fs::write(
        &path,
        format!("if [ \"$1\" = -G ]; then {config}; fi\n{script}"),
    )?;
    let mut command = yi_tools::command("sh");
    command.arg(path);
    Ok(command)
}

fn effective(options: &[String], dest: &str) -> Result<String, Box<dyn Error>> {
    let out = yi_tools::command("ssh")
        .args(["-F", "/dev/null", "-G"])
        .args(options)
        .arg(dest)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

#[test]
fn a_magicdns_name_a_short_name_and_a_tailnet_address_each_reach_the_peer() -> TestResult {
    let status = status_with(|_| {})?;
    for dest in [
        "forge",
        "FORGE.example-tailnet.invalid",
        "owner@100.128.102.103",
        "[fd7a:115c:a1e0::1]",
    ] {
        let route = status.peer(dest).map(|peer| peer.route());
        assert_eq!(route, Some(Some(Route::Direct)), "{dest}");
    }
    assert!(status.peer("forge.example.com").is_none());
    assert!(status.peer("100.128.102.199").is_none());
    Ok(())
}

#[test]
fn ssh_trusts_the_keys_the_tailnet_lists_and_keeps_the_link_alive() -> TestResult {
    let dir = Scratch::new("yi tailnet keys")?;
    let status = status_with(|_| {})?;
    let options = tailnet::ssh_options("owner@forge", Some(&status), &dir)?;
    let config = effective(&options, "owner@forge")?;
    let file = dir.join("forge.example-tailnet.invalid.known_hosts");
    let line = |key: &str| {
        config
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(
        line("globalknownhostsfile "),
        format!(
            "globalknownhostsfile /etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2 {}",
            file.display()
        )
    );
    assert_eq!(line("serveraliveinterval "), "serveraliveinterval 15");
    assert_eq!(line("serveralivecountmax "), "serveralivecountmax 3");
    assert_eq!(line("batchmode "), "batchmode yes");
    assert_eq!(line("clearallforwardings "), "clearallforwardings yes");
    assert_eq!(line("stricthostkeychecking "), "stricthostkeychecking ask");
    let listed: Value = serde_json::from_str(FIXTURE)?;
    let listed = &listed["Peer"]["nodekey:0000000000000000000000000000000000000000000000000000000000000002"]
        ["sshHostKeys"];
    for name in ["forge", "forge.example-tailnet.invalid", "100.128.102.103"] {
        let found = yi_tools::command("ssh-keygen")
            .args(["-F", name, "-f"])
            .arg(&file)
            .output()?;
        let found = String::from_utf8(found.stdout)?;
        let keys: Vec<&str> = found
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect();
        assert_eq!(keys.len(), 3, "{name}: {found}");
        for key in listed
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            assert!(
                keys.iter().any(|line| line.ends_with(key)),
                "{name} lacks {key}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_host_the_tailnet_lists_no_keys_for_keeps_the_users_own_trust() -> TestResult {
    let dir = Scratch::new("yi-tailnet-unlisted")?;
    let status = status_with(|_| {})?;
    for dest in ["phone", "example.com"] {
        let options = tailnet::ssh_options(dest, Some(&status), &dir)?;
        let config = effective(&options, dest)?;
        assert!(
            config.contains(
                "globalknownhostsfile /etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2\n"
            ),
            "{dest}"
        );
        assert!(config.contains("serveraliveinterval 15\n"), "{dest}");
    }
    assert_eq!(std::fs::read_dir(&dir)?.count(), 0);
    Ok(())
}

#[test]
fn every_concurrent_writer_leaves_a_whole_key_file() -> TestResult {
    let dir = Scratch::new("yi-tailnet-race")?;
    let status = status_with(|_| {})?;
    let file = dir.join("forge.example-tailnet.invalid.known_hosts");
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..16)
            .map(|_| {
                scope.spawn(|| -> Result<usize, String> {
                    tailnet::ssh_options("forge", Some(&status), &dir)
                        .map_err(|error| error.to_string())?;
                    let text = std::fs::read_to_string(&file).map_err(|error| error.to_string())?;
                    Ok(text.lines().count())
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().map_err(|_| "worker panicked")?, Ok(3));
        }
        Ok::<(), Box<dyn Error>>(())
    })?;
    assert_eq!(std::fs::read_dir(&dir)?.count(), 1);
    Ok(())
}

#[test]
fn a_tailscale_check_is_shown_with_its_address_once_the_first_reply_is_late() -> TestResult {
    let dir = Scratch::new("yi-tailnet-check")?;
    let script = format!(
        "printf '{}' >&2\nexec sleep 30\n",
        CHECK_BANNER.replace('\n', "\\n")
    );
    let started = Instant::now();
    let refused = tailnet::probe(
        fake_ssh(&dir, None, &script)?,
        "forge",
        None,
        &dir,
        Duration::from_secs(1),
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "waited {:?}",
        started.elapsed()
    );
    let Err(refused @ Refused::Check { .. }) = refused else {
        return Err(format!("not a check: {refused:?}").into());
    };
    assert_eq!(
        refused.to_string(),
        "forge wants a Tailscale check: open https://login.tailscale.com/a/1f2e3d4c5b6a"
    );
    let silent = tailnet::probe(
        fake_ssh(&dir, None, "exec sleep 30\n")?,
        "forge",
        None,
        &dir,
        Duration::from_secs(1),
    );
    assert_eq!(
        silent.map_err(|refused| refused.to_string()),
        Err("no reply from forge within 1s".to_owned())
    );
    Ok(())
}

#[test]
fn a_policy_refusal_passes_sshs_words_through_with_what_to_run() -> TestResult {
    let dir = Scratch::new("yi-tailnet-policy")?;
    let status = status_with(|_| {})?;
    let script = format!("printf '{}' >&2\nexit 255\n", POLICY.replace('\n', "\\n"));
    let refused = tailnet::probe(
        fake_ssh(&dir, None, &script)?,
        "forge",
        Some(&status),
        &dir,
        Duration::from_secs(10),
    );
    let text = refused
        .map_err(|refused| refused.to_string())
        .err()
        .unwrap_or_default();
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("tailscale: tailnet policy does not permit you to SSH to this node")
    );
    assert_eq!(
        lines.next(),
        Some("Connection closed by 100.128.102.103 port 22")
    );
    assert_eq!(
        lines.next(),
        Some(
            "the tailnet's SSH policy refuses this login: add an ssh rule for it to the tailnet policy file, then retry `ssh forge`"
        )
    );
    assert_eq!(lines.next(), None);
    Ok(())
}

#[test]
fn each_tailnet_failure_names_what_to_run() -> TestResult {
    let refused = "ssh: connect to host forge port 22: Operation timed out";
    let stopped = status_with(|json| json["BackendState"] = "Stopped".into())?;
    let lapsed = status_with(|json| json["BackendState"] = "NeedsLogin".into())?;
    let expired = status_with(|json| forge(json)["Expired"] = true.into())?;
    let offline = status_with(|json| forge(json)["Online"] = false.into())?;
    let cases = [
        (
            &stopped,
            "Tailscale is Stopped on this machine: run `tailscale up`",
        ),
        (
            &lapsed,
            "this machine's Tailscale login has lapsed: run `tailscale up`",
        ),
        (
            &expired,
            "forge's Tailscale key has expired: run `tailscale up` on forge, or turn off its key expiry in the admin console",
        ),
        (
            &offline,
            "forge is offline on the tailnet: start it, then check `tailscale status`",
        ),
    ];
    for (status, hint) in cases {
        assert_eq!(
            tailnet::explain("forge", refused, Some(status)).as_deref(),
            Some(hint)
        );
    }
    let running = status_with(|_| {})?;
    assert_eq!(tailnet::explain("forge", refused, Some(&running)), None);
    assert_eq!(tailnet::explain("forge", refused, None), None);
    let mismatch = "Host key verification failed.\r\n";
    assert!(
        tailnet::explain("forge", mismatch, Some(&running))
            .is_some_and(|hint| hint.contains("sshHostKeys"))
    );
    Ok(())
}

#[test]
fn the_status_row_reads_direct_or_relayed() -> TestResult {
    let direct = status_with(|_| {})?;
    let relayed = status_with(|json| forge(json)["CurAddr"] = "".into())?;
    let peer_relayed = status_with(|json| {
        forge(json)["CurAddr"] = "".into();
        forge(json)["PeerRelay"] = "100.128.102.105:40000:vni:7".into();
    })?;
    let row = |status: &Status| {
        status
            .peer("forge")
            .and_then(|peer| peer.route())
            .map(|route| route.to_string())
    };
    assert_eq!(row(&direct).as_deref(), Some("direct"));
    assert_eq!(row(&relayed).as_deref(), Some("relay (lax)"));
    assert_eq!(row(&peer_relayed).as_deref(), Some("peer relay"));
    assert_eq!(direct.peer("phone").and_then(|peer| peer.route()), None);
    Ok(())
}

#[test]
fn the_peer_is_the_machine_the_users_ssh_config_reaches() -> TestResult {
    let dir = Scratch::new("yi-tailnet-alias")?;
    let status = status_with(|_| {})?;
    for (hostname, trusted) in [
        ("forge.example-tailnet.invalid", true),
        ("192.0.2.9", false),
    ] {
        let script = format!("printf '%s\\n' \"$@\" > '{}'\n", dir.join("args").display());
        tailnet::probe(
            fake_ssh(&dir, Some(hostname), &script)?,
            "forge",
            Some(&status),
            &dir,
            Duration::from_secs(10),
        )?;
        let args = std::fs::read_to_string(dir.join("args"))?;
        assert_eq!(
            args.contains("GlobalKnownHostsFile="),
            trusted,
            "{hostname}: {args}"
        );
        assert!(args.ends_with("forge\ntrue\n"), "{args}");
    }
    Ok(())
}
