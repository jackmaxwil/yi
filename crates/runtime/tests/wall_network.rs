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
        let mode = yi_permission::PermissionMode::Auto;
        PermissionBroker::new(mode, cwd.to_path_buf(), Vec::new(), None, events)
            .with_sandbox(Some(sandbox))
    }

    /// Whether `nc`, contained by the profile a bash call under `wall` gets, connects to `port`.
    fn reaches(root: &Path, wall: &Wall, port: u16) -> Result<bool, Box<dyn Error>> {
        let profile = broker(root, &root.join("home")).sandbox_for(root, wall, &[]);
        let profile = profile.ok_or("no profile")?;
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
    /// origin URL is what shows whether the lane was kept; the command itself reaches no remote.
    #[tokio::test]
    async fn a_launch_walled_lane_neither_fetches_from_nor_pushes_to_a_walled_origin() -> TestResult
    {
        crate::seatbelt_support::seatbelt()?;
        let repo = crate::git_lane::Repo::new("walled-origin")?;
        let origin = "https://Forge.Walled.example/team/repo.git";
        crate::git_lane::git(&repo.project, &["remote", "set-url", "origin", origin])?;
        let config = "git config --get-regexp '^url\\.'; true";
        let other = walled(&["https://elsewhere.example/"], Table::default()).launched()?;
        let kept = bash(&repo.project, &other, config).await?;
        assert!(kept.contains("insteadof"), "no lane to start from: {kept}");
        let entry = "https://forge.walled.example/team";
        for (wall, lane) in [
            (walled(&[entry], Table::default()).launched()?, false),
            (
                walled(&[entry], inert("effect:lane.remote")).launched()?,
                true,
            ),
            (walled(&[entry], Table::default()), true),
        ] {
            let said = bash(&repo.project, &wall, config).await?;
            assert_eq!(said.contains("insteadof"), lane, "{said}");
            let row = "no fetch or push to forge.walled.example for this command";
            assert_eq!(said.to_lowercase().contains(row), !lane, "{said}");
        }
        Ok(())
    }
}
