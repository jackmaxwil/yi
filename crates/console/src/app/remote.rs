//! A console joined to another machine's daemon: what reads this machine's disk or screen is
//! routed to that machine or refused, and every refusal names what is missing and the way to it.

use serde_json::{Map, Value, json};

use super::{App, Outbound, RequestKind};

impl App {
    pub(super) fn joined(&self) -> Option<&str> {
        self.state
            .remote
            .as_ref()
            .map(|remote| remote.host.as_str())
    }

    /// Invariant: a joined home starts the session in its own checkout of this workspace, so
    /// the workspace id rides along to pick it; an unbound checkout sends the path alone.
    pub(super) fn new_session_params(&self, root: &str) -> Value {
        let mut yi = Map::from_iter([("shows".to_owned(), json!(true))]);
        if let Some(workspace) = self
            .state
            .remote
            .as_ref()
            .and_then(|remote| remote.workspace.as_ref())
        {
            yi.insert("workspace".to_owned(), json!(workspace));
        }
        json!({"cwd": root, "_meta": {"yi": yi}})
    }

    pub(super) fn files_off(&self) -> Option<String> {
        self.joined().map(|host| {
            format!(
                "[no tree: this console is joined to {host}, whose files are not on this \
                 machine · ⌥y opens a terminal on {host} in the session's directory]"
            )
        })
    }

    pub(super) fn shell_argv(&self, dir: &str, shell: String) -> Vec<String> {
        let Some(remote) = &self.state.remote else {
            return vec![shell];
        };
        let quoted = dir.replace('\'', "'\\''");
        let command = format!("cd '{quoted}' && exec \"${{SHELL:-/bin/sh}}\" -l");
        ["ssh", "-t", &remote.ssh, &command]
            .map(str::to_owned)
            .to_vec()
    }

    pub(super) fn show_off(&self, path: &std::path::Path) -> Option<String> {
        self.joined().map(|host| {
            format!(
                "The console is joined to {host} and does not read {host}'s files, so it cannot \
                 show {}; quote the lines in your reply instead.",
                path.display()
            )
        })
    }

    pub(super) fn open_with(&mut self, outbound: &Outbound, name: String, text: String) {
        if let Some(host) = self.joined() {
            let refused = format!(
                "[Open with starts {name} on {host}'s screen, not this one; refused for a console \
                 joined to {host} · Copy puts the text on this machine's clipboard]"
            );
            return self.note(&refused);
        }
        let params = json!({"name": name, "text": text});
        self.send_request(outbound, RequestKind::Open(name), "_yi/open", params);
    }

    pub(super) fn ask_title(&self, title: &str) -> String {
        match self.joined() {
            Some(host) => format!("{title} · paths on {host}"),
            None => title.to_owned(),
        }
    }
}

/// Keys, theme and pacing still read this machine's own config; the page edits the home's.
pub(crate) fn settings_title(remote: Option<&crate::model::RemoteHome>) -> String {
    remote.map_or_else(
        || "Settings".to_owned(),
        |remote| format!("Settings on {}", remote.host),
    )
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::{Value, json};
    use yi_types::acp::{AcpShowOutcome, AcpShowParams, AcpShowStrength};

    use crate::app::{App, Outbound};
    use crate::model::{PaneContent, RemoteHome, SessionId};

    type TestResult = Result<(), Box<dyn Error>>;

    fn joined(workspace: Option<&str>) -> App {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/Users/me/repo".to_owned(), theme);
        app.state.remote = Some(RemoteHome {
            host: "forge".to_owned(),
            ssh: "me@forge".to_owned(),
            workspace: workspace.map(str::to_owned),
        });
        app
    }

    fn sent(frames: &std::sync::mpsc::Receiver<String>) -> Vec<Value> {
        frames
            .try_iter()
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect()
    }

    /// Dies with the client's own path as the only word on where to start: the home has no
    /// `/Users/me/repo`, so the workspace id is what picks its checkout.
    #[test]
    fn a_joined_console_starts_a_session_by_workspace_id() {
        let params = joined(Some("ws-7f3a")).new_session_params("/Users/me/repo");
        assert_eq!(
            params.pointer("/_meta/yi/workspace"),
            Some(&json!("ws-7f3a"))
        );
        assert_eq!(params.pointer("/_meta/yi/shows"), Some(&json!(true)));
        let unbound = joined(None).new_session_params("/Users/me/repo");
        assert_eq!(unbound.pointer("/_meta/yi/workspace"), None);
    }

    #[test]
    fn a_started_launch_mode_is_sent_once_for_a_session() -> TestResult {
        let mut app = joined(None);
        app.launch_mode = Some("yolo".to_owned());
        app.state.link = crate::model::Link::Connected;
        let (outbound, frames) = crate::client::Outbound::capture();
        app.apply_launch_mode(&outbound, &SessionId("s1".to_owned()));
        app.apply_launch_mode(&outbound, &SessionId("s1".to_owned()));
        let frames = sent(&frames);
        assert_eq!(frames.len(), 1, "the started mode is sent once");
        let request = frames.first().ok_or("no mode request")?;
        assert_eq!(request["method"], "session/set_config_option");
        assert_eq!(request["params"]["configId"], "mode");
        assert_eq!(request["params"]["value"], "yolo");
        outbound.shutdown();
        Ok(())
    }

    /// Dies with the pane running this machine's shell, or with a directory holding a quote
    /// breaking out of `cd`: the remote shell parses the command, so this one parses it here.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs the command line through a real POSIX shell, its only judge"
    )]
    fn a_joined_terminal_is_ssh_into_the_sessions_directory_on_the_home() -> TestResult {
        let scratch = std::env::temp_dir().join(format!("yi-remote-pty-{}", std::process::id()));
        let dir = scratch.join("it's here");
        std::fs::create_dir_all(&dir)?;
        let shell = scratch.join("pwd-shell");
        std::fs::write(&shell, "#!/bin/sh\npwd -P\n")?;
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        let argv = joined(Some("ws")).shell_argv(&dir.display().to_string(), "/bin/zsh".to_owned());
        let [ssh, tty, dest, command] = argv.as_slice() else {
            return Err(format!("not ssh -t dest command: {argv:?}").into());
        };
        assert_eq!(
            (ssh.as_str(), tty.as_str(), dest.as_str()),
            ("ssh", "-t", "me@forge")
        );
        let ran = std::process::Command::new("/bin/sh")
            .args(["-c", command])
            .env("SHELL", &shell)
            .output()?;
        let landed = String::from_utf8(ran.stdout)?;
        let wanted = std::fs::canonicalize(&dir)?;
        std::fs::remove_dir_all(&scratch)?;
        assert_eq!(landed.trim_end(), wanted.display().to_string());
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let local = App::new("/r".to_owned(), theme);
        assert_eq!(
            local.shell_argv("/r", "/bin/zsh".to_owned()),
            vec!["/bin/zsh"]
        );
        Ok(())
    }

    /// Dies with a file the worker named opened off this machine's disk: a path that exists
    /// here too showed this machine's copy as the home's.
    #[test]
    fn a_joined_console_refuses_to_show_a_file_and_says_what_to_do() -> TestResult {
        let mut app = joined(Some("ws"));
        let session = SessionId("s-a".to_owned());
        let chat = app.make_chat(&session);
        if let Some(pane) = app.state.focused_pane_mut() {
            pane.content = PaneContent::Session {
                session: Some(session.clone()),
                chat: Some(chat),
            };
        }
        let here = std::env::temp_dir().join(format!("yi-remote-show-{}.rs", std::process::id()));
        std::fs::write(&here, "fn main() {}\n")?;
        let params = AcpShowParams {
            session_id: session.0.clone(),
            address: here.display().to_string(),
            cwd: "/".to_owned(),
            strength: AcpShowStrength::Tab,
        };
        let shown = app.shown(&params);
        std::fs::remove_file(&here)?;
        assert_eq!(shown.outcome, AcpShowOutcome::Refused);
        let note = shown.note.unwrap_or_default();
        assert!(
            note.contains("joined to forge") && note.contains("quote the lines"),
            "{note}"
        );
        Ok(())
    }

    /// Dies with `_yi/open` sent: the home's daemon would start the app on a screen nobody at
    /// this console is looking at.
    #[test]
    fn a_joined_console_refuses_open_with_by_name() {
        let mut app = joined(Some("ws"));
        let (outbound, frames) = Outbound::capture();
        app.open_with(&outbound, "Zed".to_owned(), "text".to_owned());
        assert!(sent(&frames).is_empty(), "nothing goes to the home");
        let banner = app.state.banner.clone().unwrap_or_default();
        assert!(
            banner.contains("Open with starts Zed on forge's screen"),
            "{banner}"
        );
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut local = App::new("/r".to_owned(), theme);
        local.state.link = crate::model::Link::Connected;
        local.open_with(&outbound, "Zed".to_owned(), "text".to_owned());
        let methods: Vec<Value> = sent(&frames)
            .into_iter()
            .map(|f| f["method"].clone())
            .collect();
        assert_eq!(methods, vec![json!("_yi/open")]);
    }
}
