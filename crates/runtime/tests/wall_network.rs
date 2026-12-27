//! A launch wall's `deny_url` on the network: loopback narrowed to the egress proxy, a host with
//! no sandbox for the network refused, and the lane remote dropped when its host is walled.
use std::error::Error;

use yi_runtime::Wall;
use yi_runtime::wall::table::{LAUNCHED, Table};

type TestResult = Result<(), Box<dyn Error>>;

fn walled(urls: &[&str], table: Table) -> Wall {
    Wall {
        deny_url: urls.iter().map(|url| (*url).to_owned()).collect(),
        table,
        ..Wall::default()
    }
}

/// Where Seatbelt cannot hold a contained process's network, a launch wall with a web entry
/// leaves it no shell, naming why; a wall a model gave, or one with no web entry, keeps it.
#[test]
fn a_host_whose_sandbox_leaves_the_network_open_runs_no_shell_under_a_web_wall() -> TestResult {
    let table = Table::default();
    let web = walled(&["https://walled.example/"], table).launched()?;
    for name in ["bash", "ipython", "exec.spawn", "tree.check"] {
        let said = table.unconfined(name, (&web, true, false), LAUNCHED);
        let said = said.unwrap_or_default();
        assert!(
            said.contains("holds files but not the network") && said.contains("deny_url"),
            "{name}: {said}"
        );
        assert_eq!(table.unconfined(name, (&web, true, true), LAUNCHED), None);
    }
    let model = walled(&["https://walled.example/"], table);
    assert_eq!(
        table.unconfined("bash", (&model, true, false), LAUNCHED),
        None
    );
    let history = walled(&["history://"], table).launched()?;
    assert_eq!(
        table.unconfined("bash", (&history, true, false), LAUNCHED),
        None
    );
    Ok(())
}

#[cfg(target_os = "macos")]
mod seatbelt {
    use super::*;
    use crate::scratch::Scratch;

    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;

    use serde_json::json;
    use yi_runtime::PermissionBroker;
    use yi_runtime::wall::table::{Meet, Row};

    /// The real table with `name`'s row switched inert, as the refute pass switches it.
    fn inert(name: &str) -> Table {
        let inert = Meet::Inert("refute");
        let switched: Vec<Row> = (Table::default().0.iter())
            .map(|row| match row.name == name {
                true => Row {
                    name: row.name,
                    read: inert,
                    write: inert,
                    url: inert,
                },
                false => *row,
            })
            .collect();
        Table(Box::leak(switched.into_boxed_slice()))
    }

    fn broker(cwd: &Path, home: &Path) -> PermissionBroker {
        let sandbox = yi_tools::Sandbox::for_workspace(cwd, home, None);
        let events = tokio::sync::broadcast::channel(8).0;
        let mode = yi_permission::PermissionMode::Ask;
        let asker: yi_runtime::Asker = Arc::new(|_| yi_runtime::AskOutcome::AllowOnce);
        PermissionBroker::new(mode, cwd.to_path_buf(), Vec::new(), Some(asker), events)
            .with_sandbox(Some(sandbox))
    }

    /// Whether `nc`, contained by the profile a bash call under `wall` gets, connects to `port`.
    fn reaches(root: &Path, wall: &Wall, port: u16) -> Result<bool, Box<dyn Error>> {
        let profile = broker(root, &root.join("home")).sandbox_for(root, wall, &[]);
        let profile = profile?.ok_or("no profile")?;
        let port = port.to_string();
        let (launcher, args) = profile.wrap("/usr/bin/nc", &["-z", "-G", "2", "127.0.0.1", &port]);
        let out = yi_tools::keyless_command(&launcher).args(&args).output()?;
        Ok(out.status.success())
    }

    /// Dies with loopback left open: a launch wall named a local service by address, and a
    /// contained `curl --noproxy '*'` reached it past the proxy that judges names.
    #[test]
    fn a_launch_wall_naming_a_loopback_address_leaves_only_the_proxy_port() -> TestResult {
        crate::seatbelt_support::seatbelt()?;
        let root = Scratch::new("yi-wall-loopback")?;
        let service = TcpListener::bind("127.0.0.1:0")?;
        let port = service.local_addr()?.port();
        let proxy = yi_runtime::egress::Proxy::shared()?.port();
        for entry in [
            format!("http://127.0.0.1:{port}/"),
            format!("http://localhost:{port}"),
            format!("http://LOCALHOST.:{port}/admin"),
            format!("http://[::1]:{port}/"),
            format!("ws://127.0.0.1:{port}/"),
            format!("http://localhost.localdomain:{port}/"),
            format!("http://2130706433:{port}/"),
            "https://0x7f.1/".to_owned(),
            "http://app.localhost/".to_owned(),
        ] {
            let launched = walled(&[&entry], Table::default()).launched()?;
            assert!(!reaches(&root, &launched, port)?, "{entry}: reached");
            assert!(reaches(&root, &launched, proxy)?, "{entry}: no proxy");
            let model = walled(&[&entry], Table::default());
            assert!(reaches(&root, &model, port)?, "{entry}: a model's wall");
        }
        let named = walled(&["https://walled.example/"], Table::default()).launched()?;
        assert!(
            reaches(&root, &named, port)?,
            "a public name narrowed loopback"
        );
        let entry = format!("http://127.0.0.1:{port}/");
        let refuted = walled(&[&entry], inert("effect:egress")).launched()?;
        assert!(
            reaches(&root, &refuted, port)?,
            "still narrowed with its row inert"
        );
        Ok(())
    }

    /// One bash call under `wall` through the seam a session runs, its broker holding Seatbelt.
    async fn bash(cwd: &Path, wall: &Wall, command: &str) -> Result<String, Box<dyn Error>> {
        let tool = (yi_tools::builtin_tools().into_iter()).find(|tool| tool.name() == "bash");
        let broker = broker(cwd, &cwd.join("home")).for_child(wall, cwd);
        let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
        let adapter = yi_runtime::ToolAdapter::new(
            tool.ok_or("bash")?,
            cwd.into(),
            cancelled,
            Some(Arc::new(broker)),
        )
        .with_wall(wall.clone());
        let args = json!({"command": command})
            .as_object()
            .cloned()
            .unwrap_or_default();
        let signal = yi_loop::interrupt::InterruptSignal::default();
        let outcome = yi_loop::AgentTool::execute(&adapter, "c1", args, &signal).await;
        Ok(json!(outcome.result).to_string())
    }

    /// Dies with the lane kept: a contained `git push` handed the outbox to a host-side push to
    /// an origin the launch wall walls, and a fetch refreshed from it. The lane's rewrite of the
    /// origin URL shows whether it was kept; only a walled command's push could reach a remote.
    #[tokio::test]
    async fn a_launch_walled_lane_neither_fetches_from_nor_pushes_to_a_walled_origin() -> TestResult
    {
        crate::seatbelt_support::seatbelt()?;
        let repo = crate::git_lane::Repo::new("walled-origin")?;
        let origin = "https://Forge.Walled.example/team/repo.git";
        crate::git_lane::git(&repo.project, &["remote", "set-url", "origin", origin])?;
        let config = "git config --get-regexp '^url\\.'; true";
        let push = "git config --get-regexp '^url\\.'; git push -q origin HEAD:refs/heads/x; true";
        let other = walled(&["https://elsewhere.example/"], Table::default()).launched()?;
        let kept = bash(&repo.project, &other, config).await?;
        assert!(kept.contains("insteadof"), "no lane to start from: {kept}");
        let entry = "https://forge.walled.example/team";
        let row = "no fetch or push to forge.walled.example for this command";
        let launched = walled(&[entry], Table::default()).launched()?;
        let said = bash(&repo.project, &launched, push).await?;
        assert!(
            !said.contains("insteadof") && said.to_lowercase().contains(row),
            "{said}"
        );
        let plain = bash(&repo.project, &launched, "echo ok").await?;
        assert_eq!(plain, bash(&repo.project, &other, "echo ok").await?);
        for wall in [
            walled(&[entry], inert("effect:lane.remote")).launched()?,
            walled(&[entry], Table::default()),
        ] {
            let said = bash(&repo.project, &wall, config).await?;
            assert!(
                said.contains("insteadof") && !said.to_lowercase().contains(row),
                "{said}"
            );
        }
        Ok(())
    }
}

/// Dies with the raw `remote.origin.url` read: a `pushInsteadOf` rewrite sent the lane's pushes
/// to a walled host its config key never named. The kernel's boot asks the same question.
#[test]
fn a_lane_whose_push_url_is_rewritten_onto_a_walled_host_is_not_kept() -> TestResult {
    let repo = crate::git_lane::Repo::new("push-rewrite")?;
    let git = |args: &[&str]| crate::git_lane::git(&repo.project, args);
    git(&[
        "remote",
        "set-url",
        "origin",
        "https://open.example/team/repo.git",
    ])?;
    git(&[
        "config",
        "url.https://forge.walled.example/.pushInsteadOf",
        "https://open.example/",
    ])?;
    let open = || {
        yi_runtime::lane::remote::GitLane::open(&repo.project, std::time::Duration::from_secs(5))
    };
    let lane = open().map(std::sync::Arc::new).ok_or("no lane")?;
    let wall = walled(&["https://forge.walled.example/"], Table::default()).launched()?;
    let (kept, host) = yi_runtime::lane::remote::GitLane::kept(Some(lane), &wall);
    assert!(
        kept.is_none() && host.as_deref() == Some("forge.walled.example"),
        "{host:?}"
    );
    let elsewhere = walled(&["https://elsewhere.example/"], Table::default()).launched()?;
    let lane = open().map(std::sync::Arc::new);
    assert!(
        yi_runtime::lane::remote::GitLane::kept(lane, &elsewhere)
            .0
            .is_some()
    );
    Ok(())
}

/// Dies with a host the proxy never sees: `bücher.example` reaches it as `xn--bcher-kva.example`
/// and `walled%2Eexample` as `walled.example`, so either entry walled nothing at launch.
#[test]
fn a_launch_wall_refuses_a_host_spelled_as_no_client_sends_it() -> TestResult {
    for entry in [
        "https://bücher.example/",
        "https://walled%2Eexample/",
        "wss://bücher.example",
    ] {
        let said = walled(&[entry], Table::default())
            .launched()
            .err()
            .map(|e| e.to_string());
        assert!(
            said.as_deref().is_some_and(|said| said.contains("xn--")),
            "{entry}: {said:?}"
        );
    }
    let punycode = walled(&["https://xn--bcher-kva.example/"], Table::default()).launched()?;
    assert!(punycode.denies_host("xn--bcher-kva.example") && !punycode.names_loopback());
    assert!(
        walled(&["http://[::1]:8080/"], Table::default())
            .launched()
            .is_ok()
    );
    Ok(())
}

/// Dies with `ws://` read as no network entry: a launch wall naming a local socket left loopback
/// open, and on a host whose sandbox leaves the network open the shell still ran.
#[test]
fn every_scheme_that_carries_a_host_is_a_network_entry_and_no_other_is() -> TestResult {
    let table = Table::default();
    for scheme in ["http", "https", "ws", "wss"] {
        let wall = walled(&[&format!("{scheme}://127.0.0.1:9/")], table).launched()?;
        assert!(wall.names_loopback(), "{scheme}");
        assert!(
            table
                .unconfined("bash", (&wall, true, false), LAUNCHED)
                .is_some(),
            "{scheme}"
        );
        let named = walled(&[&format!("{scheme}://walled.example/")], table).launched()?;
        assert!(
            named.denies_host("walled.example") && !named.names_loopback(),
            "{scheme}"
        );
    }
    for entry in ["history://", "kernel://walled.example", "local://127.0.0.1"] {
        let wall = walled(&[entry], table).launched()?;
        assert!(!wall.walls_network() && !wall.names_loopback(), "{entry}");
        assert!(
            !wall.denies_host("walled.example") && !wall.denies_host("127.0.0.1"),
            "{entry}"
        );
        assert_eq!(
            table.unconfined("bash", (&wall, true, false), LAUNCHED),
            None,
            "{entry}"
        );
    }
    Ok(())
}

/// `Wall::denies_host` as main had it, before this change, compared every entry's host.
fn main_denies_host(wall: &Wall, host: &str) -> bool {
    let bare = |authority: &str| match authority.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name.to_owned(),
        _ => authority.to_owned(),
    };
    let walls = |prefix: &str, rendered: &str| {
        rendered.strip_prefix(prefix).is_some_and(|rest| {
            rest.is_empty() || prefix.ends_with('/') || rest.starts_with(['/', '#', '?'])
        })
    };
    wall.deny_url.iter().any(|prefix| {
        let named = yi_types::url::url_authority(prefix).unwrap_or(prefix);
        bare(named).eq_ignore_ascii_case(host)
            || walls(prefix, &format!("https://{host}"))
            || walls(prefix, &format!("http://{host}"))
    })
}

/// Dies with only web schemes read as network entries: `ssh://git.corp` walled nothing at the
/// proxy and kept a lane to `git@git.corp:…`, for a model's wall as for a launch wall.
#[test]
fn a_host_in_any_scheme_but_yis_own_is_denied_as_main_denied_it() -> TestResult {
    let entries = [
        "http://a.example/x",
        "https://A.example:8443/",
        "ws://a.example",
        "ssh://git@git.corp:22/x",
        "ftp://files.corp/",
        "https://",
        "history://",
    ];
    for entry in entries {
        let wall = walled(&[entry], Table::default());
        for host in ["a.example", "git.corp", "files.corp", "other.example"] {
            let said = wall.denies_host(host);
            assert_eq!(said, main_denies_host(&wall, host), "{entry} {host}");
            assert_eq!(
                wall.clone().launched()?.denies_host(host),
                said,
                "{entry} {host}"
            );
        }
    }
    let ssh = walled(&["ssh://git.corp"], Table::default()).launched()?;
    assert!(ssh.denies_host("git.corp") && !ssh.names_loopback());
    let history = walled(&["history://x", "tree://x/", "yi://x"], Table::default());
    assert!(!history.denies_host("x") && !history.walls_network());
    let repo = crate::git_lane::Repo::new("ssh-origin")?;
    crate::git_lane::git(
        &repo.project,
        &["remote", "set-url", "origin", "git@git.corp:x/y.git"],
    )?;
    let lane =
        yi_runtime::lane::remote::GitLane::open(&repo.project, std::time::Duration::from_secs(5));
    let lane = lane.map(std::sync::Arc::new).ok_or("no lane")?;
    let (kept, host) = yi_runtime::lane::remote::GitLane::kept(Some(lane), &ssh);
    assert!(
        kept.is_none() && host.as_deref() == Some("git.corp"),
        "{host:?}"
    );
    Ok(())
}
