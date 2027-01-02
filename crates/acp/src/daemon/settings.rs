//! Daemon-handled config, local engine and app-launch requests (`_yi/settings`,
//! `_yi/set_default`, `_yi/local`, `_yi/open`, `_yi/workspaces`, `_yi/folders`,
//! `_yi/skills`).
use std::path::Path;
use std::process::Stdio;

use serde_json::{Value, json};
use yi_types::acp_app::{AcpSkillsParams, SKILLS_METHOD};
use yi_types::acp_method::{AcpOpenParams, AcpSetDefaultParams};
use yi_types::settings::SettingKind;
use yi_types::workspace::{FOLDERS_METHOD, FoldersParams, WorkspacesParams, WorkspacesResult};

use super::{ClientId, Input, Supervisor, error_frame, result_frame};

/// The verbs that list what a folder holds.
pub(super) const LISTS: [&str; 2] = [FOLDERS_METHOD, SKILLS_METHOD];

impl Supervisor {
    /// The daemon answers for the config, not a worker: a worker holds the copy it started on.
    /// The read and fsync run off the routing loop, which every client and worker waits on.
    pub(super) fn settings(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: &Value,
    ) {
        let Some(id) = id else { return };
        let home = self.options.home.clone();
        let save = method == "_yi/set_default";
        let asked: AcpSetDefaultParams = crate::method::parse(crate::method::params_of(frame));
        let (setting, value, was) = (asked.id, asked.value, asked.was);
        let input = self.input.clone();
        // Incident: saves ran side by side, so a press could overwrite the newer one it raced.
        let before = self.settings_tail.take();
        let task = tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let _ = tokio::task::spawn_blocking(move || {
                let answer = match (save, setting, value) {
                    (false, _, _) => yi_runtime::settings::current(&home),
                    (true, Some(setting), Some(value)) => {
                        yi_runtime::settings::save_over(&home, &setting, value, was)
                    }
                    (true, _, _) => Err("a save names an id and a value; null unsets".to_owned()),
                };
                let line = match answer {
                    Ok(rows) => {
                        // Asked before the list is read, so a list landing between is not missed.
                        let asking = (!save).then(yi_runtime::unlisted_providers);
                        let models = if save {
                            Vec::new()
                        } else {
                            let mut routes = yi_runtime::usable_routes();
                            let current = rows
                                .iter()
                                .filter(|row| matches!(row.kind, SettingKind::Model))
                                .filter_map(|row| row.value.as_str());
                            for current in current.filter(|current| !current.is_empty()) {
                                if !routes.iter().any(|route| route == current) {
                                    routes.push(current.to_owned());
                                }
                            }
                            // The reply never waits on a provider; the next open sees what
                            // this background pass cached.
                            let _the_next_open_tries =
                                std::thread::Builder::new().spawn(yi_runtime::warm_routes);
                            routes
                        };
                        let mut reply = crate::method::settings(rows, models);
                        if let (Some(reply), Some(asking)) = (reply.as_object_mut(), asking) {
                            reply.insert("asking".to_owned(), json!(asking));
                        }
                        result_frame(id, reply)
                    }
                    Err(why) => error_frame(id, -32602, &why),
                };
                let _ = input.send(Input::Answer(client, line));
            })
            .await;
        });
        self.settings_tail = Some(task);
    }

    /// `_yi/local`: an engine verb (`install splash`, `start mlx <model>`, …) or none for status;
    /// an install or a first start downloads, so it runs off the routing loop and answers once.
    pub(super) fn local(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let home = self.options.home.clone();
        let args = (frame.pointer("/params/args").and_then(Value::as_str))
            .unwrap_or("status")
            .to_owned();
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let text = yi_runtime::local::verb(&home, &args);
            let engines: Vec<Value> = (yi_runtime::local::ENGINES.into_iter())
                .map(|engine| yi_runtime::local::status(&home, engine).json())
                .collect();
            let line = result_frame(id, json!({"text": text, "engines": engines}));
            let _ = input.send(Input::Answer(client, line));
        });
    }

    /// `_yi/workspaces`: the checkouts this machine is home to, after recording one if asked.
    pub(super) fn workspaces(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let yi = self.options.home.join(".yi");
        let params: WorkspacesParams = crate::method::parse(crate::method::params_of(frame));
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let listed = (params.record.as_ref())
                .map_or(Ok(()), |row| yi_runtime::workspace::record(row, &yi))
                .and_then(|()| yi_runtime::workspace::listing(&yi));
            let line = match listed {
                Ok(workspaces) => {
                    let listed = serde_json::to_value(WorkspacesResult { workspaces });
                    result_frame(id, listed.unwrap_or_default())
                }
                Err(why) => error_frame(id, -32603, &why),
            };
            let _ = input.send(Input::Answer(client, line));
        });
    }

    /// What one folder of this machine holds: the folders in it, its home's when none is named, or
    /// the skills a `$` may name there. Off the routing loop, since both walk the disk.
    pub(super) fn lists(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: &Value,
    ) {
        let Some(id) = id else { return };
        let params = crate::method::params_of(frame);
        let (home, input) = (self.options.home.clone(), self.input.clone());
        let folders = method == FOLDERS_METHOD;
        let asked: FoldersParams = crate::method::parse(params);
        let within: AcpSkillsParams = crate::method::parse(params);
        tokio::task::spawn_blocking(move || {
            let read = if folders {
                let at = asked.path.map_or(home, Into::into);
                yi_runtime::workspace::folders(&at)
                    .map(|listed| serde_json::to_value(listed).unwrap_or_default())
            } else if Path::new(&within.cwd).is_absolute() {
                let found = yi_runtime::skills::discover(Path::new(&within.cwd), &home);
                let found = found.into_iter().map(|it| (it.name, it.description));
                Ok(crate::method::skills(found))
            } else {
                let cwd = within.cwd;
                Err(format!("{cwd}: a folder is named by its absolute path"))
            };
            let line = match read {
                Ok(listed) => result_frame(id, listed),
                Err(why) => error_frame(id, -32602, &why),
            };
            let _ = input.send(Input::Answer(client, line));
        });
    }

    /// A message opened in an app the person listed: the daemon runs it, since the console never
    /// spawns, and only an app named in config.json can run.
    pub(super) fn open(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        if let Some(refused) = self.refuse_peer(
            client,
            "_yi/open",
            "starts an app on this host's own screen",
        ) {
            return self.send_client(client, error_frame(id, -32002, &refused));
        }
        let home = self.options.home.clone();
        let AcpOpenParams { name, text, .. } =
            crate::method::parse(crate::method::params_of(frame));
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let opened = yi_runtime::settings::open(&home, &name, &text).and_then(|argv| {
                spawn_app(&argv).map_err(|error| format!("{name}: {error}"))?;
                Ok(argv)
            });
            let line = match opened {
                Ok(argv) => result_frame(id, crate::method::open(argv)),
                Err(why) => error_frame(id, -32602, &why),
            };
            let _ = input.send(Input::Answer(client, line));
        });
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "an Open in app is one the person named in config.json; nothing else can be run"
)]
fn spawn_app(argv: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let (program, args) = argv.split_first().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    // Invariant: a dropped Child is never reaped, so each launch would leave a zombie in the
    // long-lived daemon; a thread waits it out without holding the reply.
    let _else_a_zombie = std::thread::Builder::new().spawn(move || child.wait());
    Ok(())
}
