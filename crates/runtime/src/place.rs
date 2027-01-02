//! The place broker: microVMs the host starts and owns for a cell, outside the cell's sandbox.
//! A cell sends typed requests; it never names a program, a host path or a flag.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::args::Args;
use crate::permission::{PermissionAsk, PermissionBroker};

mod hosts;
mod lane;
mod owner;
mod rest;
mod serve;
mod snapshot;
mod spec;
use hosts::host_ssh;
pub(crate) use hosts::verb as host_verb;
pub use hosts::{configure_hosts, switch};
pub(crate) use lane::{LaneBox, run_once};
pub use owner::held;
pub(crate) use owner::sweep;
use owner::{note_serve, own};
pub use rest::{forget, forget_all};
pub use snapshot::snapshot;
use spec::{Egress, Spec, spec_of};

const PROGRAM: &str = "boxlite";
const INSTALL: &str = "curl -fsSL https://sh.boxlite.ai | sh";
const PULL: Duration = Duration::from_secs(600);
const CALL: Duration = Duration::from_secs(120);
const MAX_CALL: Duration = Duration::from_secs(900);
const READY: Duration = Duration::from_secs(30);
const MAX_BOXES: usize = 4;
const MAX_CPUS: u64 = 4;
const MAX_MEMORY_MIB: u64 = 4096;
const MAX_FILE: usize = 1 << 20;
const NAME_MAX: usize = 48;

/// The two programs a box needs: `boxlite`, and `ssh` for a box on another host. A path of
/// `None` is looked up on the host's PATH.
#[derive(Clone, Default)]
pub(crate) struct Program {
    boxlite: Option<PathBuf>,
    ssh: Option<PathBuf>,
}

impl Program {
    #[cfg(test)]
    fn at(boxlite: PathBuf, ssh: Option<PathBuf>) -> Self {
        Self {
            boxlite: Some(boxlite),
            ssh,
        }
    }

    fn command(&self, cwd: &Path) -> Result<std::process::Command, String> {
        match &self.boxlite {
            None => yi_tools::host_command(PROGRAM, cwd)
                .map_err(|error| format!("place: {error}; install it with: {INSTALL}")),
            Some(path) => Ok(yi_tools::keyless_command(path)),
        }
    }

    fn ssh_command(&self, cwd: &Path) -> Result<std::process::Command, String> {
        let mut command = match &self.ssh {
            None => yi_tools::host_command("ssh", cwd)
                .map_err(|error| format!("place: {error}; a remote host needs ssh"))?,
            Some(path) => yi_tools::keyless_command(path),
        };
        command.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        Ok(command)
    }

    fn resolved(&self, cwd: &Path) -> Result<String, String> {
        let command = self.command(cwd)?;
        Ok(command.get_program().to_string_lossy().into_owned())
    }
}

#[derive(Clone)]
struct Live {
    dir: PathBuf,
    port: u16,
    key: String,
    /// `None` while the box rests: its session was unloaded, and its next use starts it again.
    serve: Option<u32>,
    /// Whether it ran as it was put to rest: one stopped by hand stays stopped.
    resumes: bool,
    image: String,
    ports: Vec<(u16, u16)>,
    lane: Option<PathBuf>,
    remote: Option<Remote>,
}

/// A box on another machine: the `ssh` destination and the directory its state lives in there.
#[derive(Clone)]
struct Remote {
    dest: String,
    dir: String,
}

struct Boxes {
    program: Program,
    cwd: PathBuf,
    live: BTreeMap<String, Live>,
}

impl Drop for Boxes {
    fn drop(&mut self) {
        for (name, live) in std::mem::take(&mut self.live) {
            teardown(
                &self.program,
                &self.cwd,
                &live.dir,
                &name,
                live.serve,
                live.remote.as_ref(),
            );
        }
    }
}

#[derive(Clone)]
pub(crate) struct Place {
    program: Program,
    cwd: PathBuf,
    root: PathBuf,
    broker: Option<Arc<PermissionBroker>>,
    boxes: Arc<Mutex<Boxes>>,
    store: hosts::Store,
    adopted: Arc<AtomicBool>,
    staged: Arc<AtomicU64>,
}

struct Out {
    code: Option<i32>,
    output: String,
    timed_out: bool,
    cut: Option<String>,
}

impl Out {
    fn reply(self) -> Map<String, Value> {
        let mut reply = Map::new();
        reply.insert("exit_code".to_owned(), json!(self.code));
        reply.insert("output".to_owned(), json!(self.output));
        reply.insert("timed_out".to_owned(), json!(self.timed_out));
        if let Some(cut) = self.cut {
            reply.insert("cut".to_owned(), json!(cut));
        }
        reply
    }

    fn ok(self, what: &str) -> Result<Self, String> {
        match (self.code, self.timed_out) {
            (Some(0), false) => Ok(self),
            (code, timed_out) => Err(format!(
                "place: {what} {}: {}",
                match (code, timed_out) {
                    (_, true) => "timed out".to_owned(),
                    (Some(code), _) => format!("exited {code}"),
                    (None, _) => "was killed".to_owned(),
                },
                tail(&self.output)
            )),
        }
    }
}

fn tail(text: &str) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let skip = chars.len().saturating_sub(600);
    chars.get(skip..).unwrap_or_default().iter().collect()
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "place: a lock was poisoned".to_owned())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut buf))
        .map_err(|error| format!("place: no randomness: {error}"))?;
    Ok(buf.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| format!("place: no free port: {error}"))
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().count() <= NAME_MAX
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn valid_rule(rule: &str) -> bool {
    !rule.is_empty()
        && !rule.starts_with('-')
        && rule
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*' | '/' | ':'))
}

fn under_tmp(path: &str) -> bool {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.first() == Some(&"tmp")
}

fn box_path(payload: &Map<String, Value>) -> Result<String, String> {
    let path = payload.str_of("path").unwrap_or_default();
    match path.starts_with('/') && !path.contains('\0') {
        true => Ok(path.to_owned()),
        false => Err(format!(
            "place: path must be absolute inside the box, not {path:?}"
        )),
    }
}

fn strings(payload: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(value) = payload.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| format!("place: {key} is a list of strings"))?;
    items
        .iter()
        .map(|item| match item.as_str() {
            Some(word) if !word.contains('\0') => Ok(word.to_owned()),
            _ => Err(format!("place: {key} holds only strings without NUL")),
        })
        .collect()
}

fn stop_group(pid: u32) {
    let Some(group) = crate::local::pid_of(pid) else {
        return;
    };
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Term);
    let deadline = Instant::now().checked_add(Duration::from_secs(5));
    while crate::local::alive(pid) && deadline.is_some_and(|at| Instant::now() < at) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if crate::local::alive(pid) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
    }
}

fn run(
    program: &Program,
    cwd: &Path,
    args: &[String],
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<Out, String> {
    let mut command = program.command(cwd)?;
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    let capture = yi_tools::run_captured_until(command, None, None, timeout, yi_tools::OUTPUT_CAP)
        .map_err(|error| format!("place: {PROGRAM}: {error}"))?;
    let mut output = capture.stdout;
    if !capture.stderr.is_empty() {
        output.push_str(&capture.stderr);
    }
    let cut = capture.cut.map(|(kept, total)| {
        format!(
            "[kept {kept} of {total} bytes (OUTPUT_CAP {} per stream); run the command with less output to see the rest]",
            yi_tools::OUTPUT_CAP
        )
    });
    Ok(Out {
        code: capture.exit_code,
        output,
        timed_out: capture.cancelled,
        cut,
    })
}

/// Whether the box is gone. Incident: one on a host that ssh could not reach ran on for good, as
/// the folder that said where it was went all the same; that stays now, for [`sweep`] to try again.
fn teardown(
    program: &Program,
    cwd: &Path,
    dir: &Path,
    name: &str,
    serve: Option<u32>,
    remote: Option<&Remote>,
) -> bool {
    if let Some(pid) = serve {
        stop_group(pid);
    }
    let gone = match remote {
        Some(remote) => {
            let (rdir, name) = (yi_tools::quoted(&remote.dir), yi_tools::quoted(name));
            let script = format!(
                "kill $(cat {rdir}/serve.pid) 2>/dev/null; {BOXLITE_ON_PATH} --home {rdir} rm --force {name}; rm -r -f -- {rdir}"
            );
            ssh_run(program, cwd, &remote.dest, &script, CALL).is_ok_and(|out| out.code == Some(0))
        }
        None => {
            let args = [
                "--home".to_owned(),
                text(&dir.join("home")),
                "rm".to_owned(),
                "--force".to_owned(),
                name.to_owned(),
            ];
            // A box that is gone already ends this with an error of its own.
            run(program, cwd, &args, &[], CALL).is_ok_and(|out| out.code.is_some())
        }
    };
    let _a_dir_already_gone_is_fine = match gone {
        true => std::fs::remove_dir_all(dir),
        false => std::fs::remove_file(dir.join("owner.pid")),
    };
    gone
}

const BOXLITE_ON_PATH: &str = "env PATH=\"$HOME/.local/bin:$PATH\" boxlite";

fn ssh_run(
    program: &Program,
    cwd: &Path,
    dest: &str,
    script: &str,
    timeout: Duration,
) -> Result<Out, String> {
    let mut command = program.ssh_command(cwd)?;
    command.arg(dest).arg(script);
    let capture = yi_tools::run_captured_until(command, None, None, timeout, yi_tools::OUTPUT_CAP)
        .map_err(|error| format!("place: ssh: {error}"))?;
    let mut output = capture.stdout;
    output.push_str(&capture.stderr);
    Ok(Out {
        code: capture.exit_code,
        output,
        timed_out: capture.cancelled,
        cut: None,
    })
}

fn valid_dest(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with('-')
        && dest.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':' | '%' | '[' | ']')
        })
}

fn remote_in(dir: &Path) -> Option<Remote> {
    let text = std::fs::read_to_string(dir.join("remote")).ok()?;
    let (dest, rdir) = text.split_once('\n')?;
    (valid_dest(dest) && !rdir.is_empty()).then(|| Remote {
        dest: dest.to_owned(),
        dir: rdir.to_owned(),
    })
}

impl Place {
    pub(crate) fn new(
        program: Program,
        cwd: PathBuf,
        home: &Path,
        broker: Option<Arc<PermissionBroker>>,
        store: hosts::Store,
    ) -> Self {
        let boxes = Boxes {
            program: program.clone(),
            cwd: cwd.clone(),
            live: BTreeMap::new(),
        };
        Self {
            program,
            cwd,
            root: home.join(".yi").join("place"),
            broker,
            boxes: Arc::new(Mutex::new(boxes)),
            store,
            adopted: Arc::default(),
            staged: Arc::new(AtomicU64::new(0)),
        }
    }

    fn call(
        &self,
        args: &[String],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<Out, String> {
        run(&self.program, &self.cwd, args, env, timeout)
    }

    fn remote(&self, live: &Live, verb: &[String], timeout: Duration) -> Result<Out, String> {
        let mut args = vec![
            "--url".to_owned(),
            format!("http://127.0.0.1:{}", live.port),
        ];
        args.extend(verb.iter().cloned());
        self.call(&args, &[("BOXLITE_API_KEY", &live.key)], timeout)
    }

    #[cfg(test)]
    fn stop_for_test(&self, name: &str) -> Result<(), String> {
        self.simple(
            &json!({"box": name})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            "stop",
        )
        .map(drop)
    }

    fn owner(&self) -> String {
        format!("session {}", std::process::id())
    }

    fn live(&self, payload: &Map<String, Value>) -> Result<(String, Live), String> {
        let name = payload.str_of("box").unwrap_or_default();
        let mut boxes = self.held()?;
        let live = boxes.live.get_mut(name).ok_or_else(|| {
            format!("place: no box named {name:?} in this session; `place.list` names them")
        })?;
        if live.serve.is_none() {
            self.wake(name, live)?;
        }
        Ok((name.to_owned(), live.clone()))
    }

    fn judge(&self, what: &str, reasons: &[String]) -> Result<(), String> {
        if reasons.is_empty() {
            return Ok(());
        }
        let listed = reasons.join("; ");
        if self
            .broker
            .as_ref()
            .is_some_and(|broker| broker.mode().runs_open())
        {
            return Ok(());
        }
        let Some(broker) = &self.broker else {
            return Err(format!(
                "place: {what} needs a person's yes ({listed}) and this session has none to ask; use network=False or allow_net, and no published ports"
            ));
        };
        let description = format!(
            "{what} asks for more than a box gets by default:\n- {}",
            reasons.join("\n- ")
        );
        let ask = PermissionAsk {
            title: "A box asks for wider access",
            description: &description,
            patch: None,
            changes: &[],
            grants: &[],
            tool_call_id: None,
            stop: None,
            agent: None,
        };
        match broker.confirm(&ask).allows() {
            true => Ok(()),
            false => Err(format!("place: the person did not allow {what}: {listed}")),
        }
    }

    fn remote_of(&self, spec: &Spec) -> Result<Option<Remote>, String> {
        if spec.host == crate::node::LOCAL_HOST {
            return Ok(None);
        }
        if spec.lane {
            return Err(format!(
                "place: lane=True mounts this machine's checkout, which {} cannot see; start the box without it",
                spec.host
            ));
        }
        let dest = host_ssh(&spec.host)?;
        if !valid_dest(&dest) {
            return Err(format!(
                "place: host {:?} names an ssh destination ({dest:?}) that is not one",
                spec.host
            ));
        }
        Ok(Some(Remote {
            dest,
            dir: format!(".yi-place/{}-{}", spec.name, random_hex(4)?),
        }))
    }

    fn up(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let spec = spec_of(payload, &hosts::default_host((self.store)().as_ref()))?;
        {
            let boxes = self.held()?;
            if boxes.live.contains_key(&spec.name) {
                return Err(format!(
                    "place: a box named {:?} is already up; `place.down` it or pick another name",
                    spec.name
                ));
            }
            if boxes.live.len() >= MAX_BOXES {
                return Err(format!(
                    "place: {MAX_BOXES} boxes are up (MAX_BOXES {MAX_BOXES}); `place.down` one first"
                ));
            }
        }
        let remote = self.remote_of(&spec)?;
        self.judge(&format!("box {}", spec.name), &spec.widening())?;
        let dir = self.root.join(format!("{}-{}", spec.name, random_hex(4)?));
        std::fs::create_dir_all(dir.join("home"))
            .map_err(|error| format!("{}: {error}", dir.display()))?;
        if let Some(remote) = &remote {
            let _ = std::fs::write(
                dir.join("remote"),
                format!("{}\n{}", remote.dest, remote.dir),
            );
        }
        own(&dir, &spec.name)?;
        let live = match self.start(&spec, &dir, remote.as_ref()) {
            Ok(live) => live,
            Err((error, serve)) => {
                teardown(
                    &self.program,
                    &self.cwd,
                    &dir,
                    &spec.name,
                    serve,
                    remote.as_ref(),
                );
                return Err(error);
            }
        };
        snapshot::write_box(&dir, &snapshot::state_of(&spec, &self.owner()));
        let reply = json!({
            "name": spec.name,
            "image": live.image,
            "lane": live.lane.as_ref().map(|lane| text(lane)),
            "ports": live.ports.iter().map(|(host, guest)| json!({"host": host, "guest": guest, "address": format!("127.0.0.1:{host}")})).collect::<Vec<_>>(),
        });
        lock(&self.boxes)?.live.insert(spec.name, live);
        Ok(reply.as_object().cloned().unwrap_or_default())
    }

    fn start(
        &self,
        spec: &Spec,
        dir: &Path,
        remote: Option<&Remote>,
    ) -> Result<Live, (String, Option<u32>)> {
        let fail = |error: String| (error, None);
        let mut args: Vec<String> = ["run", "--detach", "--name", &spec.name]
            .map(str::to_owned)
            .to_vec();
        if let Some(cpus) = spec.cpus {
            args.extend(["--cpus".to_owned(), cpus.to_string()]);
        }
        if let Some(mib) = spec.memory_mib {
            args.extend(["--memory".to_owned(), mib.to_string()]);
        }
        if spec.lane {
            args.extend(crate::node::mount_args(&self.cwd));
        }
        for (key, value) in &spec.env {
            args.extend(["-e".to_owned(), format!("{key}={value}")]);
        }
        for (host, guest) in &spec.ports {
            args.extend(["--publish".to_owned(), format!("{host}:{guest}")]);
        }
        match &spec.egress {
            Egress::Open => {}
            Egress::Off => args.extend(["--network".to_owned(), "disabled".to_owned()]),
            Egress::Only(rules) => rules
                .iter()
                .for_each(|rule| args.extend(["--allow-net".to_owned(), rule.clone()])),
        }
        args.extend([
            spec.image.as_str().to_owned(),
            "sleep".to_owned(),
            "infinity".to_owned(),
        ]);
        let (port, key) = (free_port().map_err(fail)?, random_hex(16).map_err(fail)?);
        let serve = match remote {
            None => (self.serve_local(dir, Some(&args), port, &key)).map_err(fail)?,
            Some(remote) => self.serve_remote(dir, remote, Some(&args), port, &key)?,
        };
        note_serve(dir, serve);
        let live = Live {
            dir: dir.to_path_buf(),
            port,
            key,
            serve: Some(serve),
            resumes: true,
            image: spec.image.as_str().to_owned(),
            ports: spec.ports.clone(),
            lane: (spec.lane && remote.is_none()).then(|| self.cwd.clone()),
            remote: remote.cloned(),
        };
        self.ready(&live).map_err(|error| (error, Some(serve)))?;
        Ok(live)
    }

    fn ready(&self, live: &Live) -> Result<(), String> {
        let until = Instant::now()
            .checked_add(READY)
            .unwrap_or_else(Instant::now);
        let list = ["list".to_owned(), "--format".to_owned(), "json".to_owned()];
        loop {
            if !live.serve.is_some_and(crate::local::alive) {
                let log = std::fs::read_to_string(live.dir.join("serve.log")).unwrap_or_default();
                return Err(format!(
                    "place: {PROGRAM} serve exited before answering: {}",
                    tail(&log)
                ));
            }
            if self
                .remote(live, &list, Duration::from_secs(10))
                .is_ok_and(|out| out.code == Some(0))
            {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(format!(
                    "place: {PROGRAM} serve did not answer within {} s (READY)",
                    READY.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn exec(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let argv = strings(payload, "argv")?;
        if argv.is_empty() {
            return Err("place: exec needs a non-empty argv".to_owned());
        }
        let mut verb = vec!["exec".to_owned()];
        for (key, value) in payload
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let value = value.as_str().ok_or("place: env values are strings")?;
            let plain =
                !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !plain || value.contains('\0') {
                return Err(format!(
                    "place: env name {key:?} takes letters, digits and '_'"
                ));
            }
            verb.extend(["-e".to_owned(), format!("{key}={value}")]);
        }
        let workdir = payload
            .str_of("workdir")
            .map(str::to_owned)
            .or_else(|| live.lane.as_deref().map(text));
        if let Some(workdir) = workdir.filter(|dir| dir.starts_with('/') && !dir.contains('\0')) {
            verb.extend(["-w".to_owned(), workdir]);
        }
        if let Some(user) = payload
            .str_of("user")
            .filter(|user| valid_name(user) || user.chars().all(|c| c.is_ascii_digit() || c == ':'))
        {
            verb.extend(["-u".to_owned(), user.to_owned()]);
        }
        if payload.bool_of("detach").unwrap_or(false) {
            verb.push("-d".to_owned());
        }
        verb.extend([name, "--".to_owned()]);
        verb.extend(argv);
        let wait = payload
            .u64_of("timeout_ms")
            .map_or(CALL, Duration::from_millis)
            .min(MAX_CALL);
        Ok(self.remote(&live, &verb, wait)?.reply())
    }

    fn stage(&self, live: &Live) -> PathBuf {
        live.dir.join(format!(
            "stage-{}",
            self.staged.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn put(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let path = box_path(payload)?;
        let content = payload
            .str_of("content")
            .ok_or("place: put needs text content")?;
        let file = self.stage(&live);
        std::fs::write(&file, content).map_err(|error| format!("place: staging: {error}"))?;
        let result = self.copy_in(&live, &name, &file, &path);
        let _ = std::fs::remove_file(&file);
        result?;
        Ok(json!({"path": path, "bytes": content.len()})
            .as_object()
            .cloned()
            .unwrap_or_default())
    }

    fn copy_in(&self, live: &Live, name: &str, file: &Path, path: &str) -> Result<(), String> {
        let cp = |to: &str| vec!["cp".to_owned(), text(file), format!("{name}:{to}")];
        if !under_tmp(path) {
            return self.remote(live, &cp(path), CALL)?.ok("cp").map(drop);
        }
        let hold = format!("/var/tmp/.yi-{}", random_hex(8)?);
        self.remote(live, &cp(&hold), CALL)?.ok("cp")?;
        let mv = ["exec", name, "--", "mv", "--", &hold, path].map(str::to_owned);
        self.remote(live, &mv, CALL)?.ok("mv").map(drop)
    }

    fn get(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let path = box_path(payload)?;
        let file = self.stage(&live);
        let result = self.copy_out(&live, &name, &path, &file).and_then(|()| {
            let bytes = std::fs::read(&file).map_err(|error| format!("place: staging: {error}"))?;
            Ok(bytes)
        });
        let _ = std::fs::remove_file(&file);
        let bytes = result?;
        let mut reply = Map::new();
        if bytes.len() > MAX_FILE {
            reply.insert(
                "cut".to_owned(),
                json!(format!("[kept {MAX_FILE} of {} bytes (MAX_FILE {MAX_FILE}); read the rest with exec and head/tail]", bytes.len())),
            );
        }
        let kept = bytes.get(..MAX_FILE).unwrap_or(&bytes);
        reply.insert("content".to_owned(), json!(String::from_utf8_lossy(kept)));
        Ok(reply)
    }

    fn copy_out(&self, live: &Live, name: &str, path: &str, file: &Path) -> Result<(), String> {
        let cp = |from: &str| vec!["cp".to_owned(), format!("{name}:{from}"), text(file)];
        if !under_tmp(path) {
            return self.remote(live, &cp(path), CALL)?.ok("cp").map(drop);
        }
        let hold = format!("/var/tmp/.yi-{}", random_hex(8)?);
        let copy = ["exec", name, "--", "cp", "-a", "--", path, &hold].map(str::to_owned);
        self.remote(live, &copy, CALL)?.ok("cp")?;
        let out = self.remote(live, &cp(&hold), CALL);
        let rm = ["exec", name, "--", "rm", "-f", "--", &hold].map(str::to_owned);
        let _ = self.remote(live, &rm, CALL);
        out?.ok("cp").map(drop)
    }

    fn net(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let mode = match payload.str_of("outbound") {
            Some(mode @ ("enabled" | "disabled")) => mode,
            _ => return Err("place: outbound is \"enabled\" or \"disabled\"".to_owned()),
        };
        let rules = strings(payload, "allow_net")?;
        if let Some(bad) = rules.iter().find(|rule| !valid_rule(rule)) {
            return Err(format!(
                "place: allow_net rule {bad:?} is not a host, *.suffix, IPv4 or CIDR"
            ));
        }
        if mode == "disabled" && !rules.is_empty() {
            return Err("place: allow_net needs outbound enabled".to_owned());
        }
        if mode == "enabled" && rules.is_empty() {
            self.judge(
                &format!("box {name}"),
                &["it can reach the whole internet from inside".to_owned()],
            )?;
        }
        let mut verb = ["network", "outbound", &name, mode]
            .map(str::to_owned)
            .to_vec();
        rules
            .iter()
            .for_each(|rule| verb.extend(["--allow-net".to_owned(), rule.clone()]));
        let done = self.remote(&live, &verb, CALL)?.ok("network outbound")?;
        self.record_egress(&name, mode, &rules);
        Ok(done.reply())
    }

    fn simple(
        &self,
        payload: &Map<String, Value>,
        verb: &str,
    ) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let mut words = vec![verb.to_owned()];
        match verb {
            "logs" => {
                let tail = payload.u64_of("tail").unwrap_or(200).min(5000);
                words.extend(["--tail".to_owned(), tail.to_string()]);
            }
            "stats" | "top" => words.extend(["--format".to_owned(), "json".to_owned()]),
            _ => {}
        }
        words.push(name.clone());
        let done = self.remote(&live, &words, CALL)?.ok(verb)?;
        match verb {
            "stop" => self.record_status(&name, "stopped"),
            "start" | "restart" => self.record_status(&name, "running"),
            _ => {}
        }
        Ok(done.reply())
    }

    fn execution(
        &self,
        payload: &Map<String, Value>,
        verb: &str,
    ) -> Result<Map<String, Value>, String> {
        let (name, live) = self.live(payload)?;
        let id = payload.str_of("execution").unwrap_or_default();
        if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("place: execution is the id `place.top` printed".to_owned());
        }
        let mut words = vec![verb.to_owned(), name, id.to_owned()];
        if verb == "signal" {
            let number = payload
                .u64_of("signal")
                .filter(|number| (1..=64).contains(number));
            words.push(
                number
                    .ok_or("place: signal is a Unix signal number, 1 to 64")?
                    .to_string(),
            );
        }
        Ok(self.remote(&live, &words, CALL)?.ok(verb)?.reply())
    }

    fn down(&self, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        let name = payload.str_of("box").unwrap_or_default().to_owned();
        let live = self.held()?.live.remove(&name);
        let live = live.ok_or_else(|| {
            format!("place: no box named {name:?} in this session; `place.list` names them")
        })?;
        teardown(
            &self.program,
            &self.cwd,
            &live.dir,
            &name,
            live.serve,
            live.remote.as_ref(),
        );
        Ok(json!({"down": name})
            .as_object()
            .cloned()
            .unwrap_or_default())
    }

    fn list(&self) -> Result<Map<String, Value>, String> {
        let boxes = self.held()?;
        let rows: Vec<Value> = boxes
            .live
            .iter()
            .map(|(name, live)| {
                json!({
                    "name": name,
                    "image": live.image,
                    "lane": live.lane.as_ref().map(|lane| text(lane)),
                    "ports": live.ports.iter().map(|(host, guest)| json!({"host": host, "guest": guest, "address": format!("127.0.0.1:{host}")})).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(json!({"boxes": rows, "cap": MAX_BOXES})
            .as_object()
            .cloned()
            .unwrap_or_default())
    }
}

pub(crate) fn register(
    registry: &mut crate::kernel::HostRegistry,
    session: &crate::AgentSession,
    wiring: &crate::wiring::RuntimeWiring,
) {
    let (cwd, broker) = (wiring.cwd.clone(), wiring.broker.clone());
    let place = Place::new(
        Program::default(),
        cwd,
        &wiring.home,
        broker,
        session.store_handle(),
    );
    register_with(registry, &place);
    let _one_kernel_per_session = session.place.set(place);
}

pub(crate) fn register_with(registry: &mut crate::kernel::HostRegistry, place: &Place) {
    type Handler = fn(&Place, &Map<String, Value>) -> Result<Map<String, Value>, String>;
    let handlers: [(&'static str, Handler); 16] = [
        ("place.up", Place::up),
        ("place.exec", Place::exec),
        ("place.put", Place::put),
        ("place.get", Place::get),
        ("place.net", Place::net),
        ("place.logs", |place, payload| place.simple(payload, "logs")),
        ("place.start", |place, payload| {
            place.simple(payload, "start")
        }),
        ("place.stop", |place, payload| place.simple(payload, "stop")),
        ("place.restart", |place, payload| {
            place.simple(payload, "restart")
        }),
        ("place.inspect", |place, payload| {
            place.simple(payload, "inspect")
        }),
        ("place.stats", |place, payload| {
            place.simple(payload, "stats")
        }),
        ("place.top", |place, payload| place.simple(payload, "top")),
        ("place.kill", |place, payload| {
            place.execution(payload, "kill")
        }),
        ("place.signal", |place, payload| {
            place.execution(payload, "signal")
        }),
        ("place.down", Place::down),
        ("place.list", |place, _| place.list()),
    ];
    for (name, handler) in handlers {
        let place = place.clone();
        registry.register(name, move |payload| {
            let place = place.clone();
            Box::pin(async move {
                crate::lease::off_executor(name, move || handler(&place, &payload)).await
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FAKE: &str = r#"#!/bin/bash
printf '%s\x1f' "key=${BOXLITE_API_KEY:+set}" "$@" >> "$0.log"
echo >> "$0.log"
args=("$@"); verb=""; i=0
while [ $i -lt $# ]; do
  case "${args[$i]}" in
    --home|--url) i=$((i+2));;
    *) verb="${args[$i]}"; break;;
  esac
done
case "$verb" in
  run) echo fakeid;;
  serve) exec sleep 120;;
  list) echo '[]';;
  exec) echo ran;;
esac
"#;

    fn scratch(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yi-place-{label}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn fake(dir: &Path) -> Result<Place, Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("boxlite");
        std::fs::write(&script, FAKE)?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
        Ok(Place::new(
            Program::at(script, None),
            dir.to_path_buf(),
            dir,
            None,
            Arc::new(|| None),
        ))
    }

    fn calls(dir: &Path) -> Vec<Vec<String>> {
        let log = std::fs::read_to_string(dir.join("boxlite.log")).unwrap_or_default();
        log.lines()
            .map(|line| {
                line.split('\x1f')
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .collect()
    }

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_spec_names_no_flag_no_path_and_no_bad_rule() {
        for bad in [
            json!({"image": "--privileged"}),
            json!({"image": "alpine", "name": "a b"}),
            json!({"image": "alpine", "name": "-x"}),
            json!({"image": "alpine", "network": false, "allow_net": ["a.com"]}),
            json!({"image": "alpine", "allow_net": ["--url=x"]}),
            json!({"image": "alpine", "ports": [[0]]}),
            json!({"image": "alpine", "ports": [[8080, 0]]}),
            json!({"image": "alpine", "env": {"A B": "1"}}),
        ] {
            assert!(spec_of(&map(bad.clone()), "local").is_err(), "{bad}");
        }
        assert!(
            under_tmp("/tmp/x")
                && under_tmp("/tmp/../tmp/x")
                && !under_tmp("/var/tmp/x")
                && !under_tmp("/tmp/../root/x")
        );
    }

    #[test]
    fn a_box_that_widens_anything_is_refused_when_no_person_can_answer() -> TestResult {
        let dir = scratch("widen")?;
        let place = fake(&dir)?;
        for widening in [
            json!({"image": "alpine"}),
            json!({"image": "alpine", "allow_net": ["a.com"], "ports": [[0, 80]]}),
            json!({"image": "alpine", "allow_net": ["a.com"], "memory_mib": 8192}),
        ] {
            let said = place.up(&map(widening.clone())).err().unwrap_or_default();
            assert!(said.contains("needs a person's yes"), "{widening}: {said}");
        }
        assert!(
            calls(&dir).is_empty(),
            "a refused box ran boxlite: {:?}",
            calls(&dir)
        );
        Ok(())
    }

    #[test]
    fn a_box_keeps_the_state_the_hosts_card_reads_and_a_policy_change_updates_it() -> TestResult {
        let dir = scratch("card")?;
        let place = fake(&dir)?;
        let mut yolo = place.clone();
        yolo.broker = Some(Arc::new(PermissionBroker::new(
            yi_permission::PermissionMode::Yolo,
            dir.clone(),
            Vec::new(),
            None,
            tokio::sync::broadcast::channel(8).0,
        )));
        yolo.up(&map(json!({
            "image": "kalilinux/kali-rolling", "name": "lab", "allow_net": ["kali.download"], "ports": [[0, 80]],
        })))?;
        let box_dir = lock(&yolo.boxes)?
            .live
            .get("lab")
            .map(|live| live.dir.clone())
            .ok_or("not up")?;
        let read =
            |dir: &Path| -> Result<yi_types::place_state::BoxState, Box<dyn std::error::Error>> {
                Ok(serde_json::from_str(&std::fs::read_to_string(
                    dir.join(yi_types::place_state::BOX_FILE),
                )?)?)
            };
        let state = read(&box_dir)?;
        assert_eq!(
            (
                state.name.as_str(),
                state.status.as_str(),
                state.host.as_str()
            ),
            ("lab", "running", "local")
        );
        assert_eq!(state.egress, yi_types::place_state::Egress::Allow);
        assert_eq!(state.allow, ["kali.download"]);
        assert_eq!(state.ports.len(), 1);
        yolo.stop_for_test("lab")?;
        assert_eq!(read(&box_dir)?.status, "stopped");
        yolo.net(&map(json!({"box": "lab", "outbound": "disabled"})))?;
        assert_eq!(read(&box_dir)?.egress, yi_types::place_state::Egress::None);
        yolo.down(&map(json!({"box": "lab"})))?;
        assert!(
            !box_dir.exists(),
            "a removed box leaves no state for the card to show"
        );
        Ok(())
    }

    #[test]
    fn a_narrow_box_starts_in_its_own_home_and_every_later_call_goes_through_serve_with_a_key()
    -> TestResult {
        let dir = scratch("narrow")?;
        let place = fake(&dir)?;
        let up = place.up(&map(
            json!({"image": "alpine", "name": "lab", "network": false, "lane": true}),
        ))?;
        assert_eq!(up.get("name"), Some(&json!("lab")));
        let ran = place.exec(&map(
            json!({"box": "lab", "argv": ["echo", "a; rm -rf /"], "env": {"K": "v w"}}),
        ))?;
        assert_eq!(ran.get("exit_code"), Some(&json!(0)));
        let all = calls(&dir);
        let run = all
            .iter()
            .find(|call| call.iter().any(|word| word == "run"))
            .ok_or("no run")?;
        assert!(
            run.iter().any(|word| word == "--home") && run.iter().any(|word| word == "--detach"),
            "{run:?}"
        );
        let network = run
            .iter()
            .position(|word| word == "--network")
            .ok_or("no --network")?;
        assert_eq!(run.get(network + 1).map(String::as_str), Some("disabled"));
        let lane = format!("{}:{}", dir.display(), dir.display());
        assert!(
            run.iter().any(|word| word == &lane),
            "the lane is not mounted: {run:?}"
        );
        assert_eq!(
            run.first().map(String::as_str),
            Some("key="),
            "a run carries no key: {run:?}"
        );
        let exec = all
            .iter()
            .find(|call| {
                call.iter().any(|word| word == "exec") && call.iter().any(|word| word == "--url")
            })
            .ok_or("exec bypassed serve")?;
        assert_eq!(exec.first().map(String::as_str), Some("key=set"));
        assert_eq!(&exec[exec.len() - 2..], ["echo", "a; rm -rf /"], "{exec:?}");
        assert!(
            exec.windows(2).any(|pair| pair == ["-e", "K=v w"]),
            "{exec:?}"
        );
        assert!(
            place
                .exec(&map(json!({"box": "nope", "argv": ["x"]})))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn down_stops_serve_removes_the_box_and_forgets_the_directory() -> TestResult {
        let dir = scratch("down")?;
        let place = fake(&dir)?;
        place.up(&map(
            json!({"image": "alpine", "name": "gone", "network": false}),
        ))?;
        let (serve, state) = {
            let boxes = lock(&place.boxes)?;
            let live = boxes.live.get("gone").ok_or("not up")?;
            (live.serve.ok_or("at rest")?, live.dir.clone())
        };
        assert!(crate::local::alive(serve));
        place.down(&map(json!({"box": "gone"})))?;
        let until = Instant::now() + Duration::from_secs(10);
        while crate::local::alive(serve) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!crate::local::alive(serve), "serve outlived its box");
        assert!(!state.exists(), "the box's directory is left");
        assert!(
            calls(&dir)
                .iter()
                .any(|call| call.iter().any(|word| word == "rm")
                    && call.iter().any(|word| word == "--force"))
        );
        assert_eq!(place.list()?.get("boxes"), Some(&json!([])));
        Ok(())
    }

    /// Dies with an unloaded session's box removed, left running, or not started again by the next
    /// use; or with one a close should remove kept.
    #[tokio::test]
    async fn an_unloaded_sessions_box_rests_starts_at_its_next_use_and_goes_at_the_close()
    -> TestResult {
        let dir = scratch("rest")?;
        let session = "rests-and-wakes";
        let store = || {
            let meta = yi_session::SessionMetadata {
                id: session.to_owned(),
                created_at: 0,
                parent_session_id: None,
                name: None,
            };
            Arc::new(Mutex::new(yi_session::SessionStore::in_memory(meta)))
        };
        let open = || -> Result<Place, Box<dyn std::error::Error>> {
            let (store, mut place) = (store(), fake(&dir)?);
            place.store = Arc::new(move || Some(store.clone()));
            Ok(place)
        };
        let verbs = |word: &str| {
            let calls = calls(&dir);
            (calls.iter())
                .filter(|call| call.iter().any(|said| said == word))
                .count()
        };
        let serving = |place: &Place| -> Result<u32, String> {
            let boxes = lock(&place.boxes)?;
            boxes
                .live
                .get("kept")
                .and_then(|live| live.serve)
                .ok_or("not served".to_owned())
        };
        let first = open()?;
        first.up(&map(
            json!({"image": "alpine", "name": "kept", "network": false}),
        ))?;
        let before = serving(&first)?;
        first.park(Some(session)).rest();
        assert!(
            !crate::local::alive(before),
            "a resting box is still served"
        );
        assert_eq!((verbs("stop"), verbs("rm")), (1, 0), "{:?}", calls(&dir));

        let second = open()?;
        second.exec(&map(json!({"box": "kept", "argv": ["true"]})))?;
        let after = serving(&second)?;
        assert!(
            crate::local::alive(after),
            "the next use did not start it again"
        );
        assert_eq!((verbs("start"), verbs("rm")), (1, 0), "{:?}", calls(&dir));

        second.park(Some(session)).rest();
        let config = crate::SessionConfig {
            system_prompt: String::new(),
            model: yi_ai::faux::faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        };
        let closing = crate::AgentSession::new(config, Arc::new(crate::ProviderStream::new(None)));
        closing.attach_store(store())?;
        let ending = closing.retire();
        // Opened again before this thread has run what the close still has to do.
        let third = open()?;
        third.up(&map(
            json!({"image": "alpine", "name": "next", "network": false}),
        ))?;
        third.park(Some(session)).rest();
        assert!(ending.within(Duration::from_secs(20)).await);
        assert_eq!(verbs("rm"), 1, "a close kept the box: {:?}", calls(&dir));
        let kept = forget(session).ok_or("the close took the next one's box")?;
        drop(kept);
        assert_eq!(verbs("rm"), 2, "{:?}", calls(&dir));
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with the box of a live host removed: by what the files say of when it was made, which a
    /// clock set since has moved, or as an older Yi notes only its number. Or with a dead one's kept.
    #[test]
    fn a_box_an_owner_that_died_left_is_swept() -> TestResult {
        let dir = scratch("sweep")?;
        let program = fake(&dir)?.program;
        let root = dir.join(".yi").join("place");
        let (dead, own_pid) = ("2147483646", std::process::id().to_string());
        let boxes = [
            ("orphan", dead, None),
            ("reused", &own_pid, Some("2147483646-0")),
            ("older", &own_pid, None),
            ("live", &own_pid, Some("")),
        ];
        for (name, pid, run) in boxes {
            let at = root.join(format!("{name}-1"));
            std::fs::create_dir_all(at.join("home"))?;
            own(&at, name)?;
            std::fs::write(at.join("owner.pid"), pid)?;
            match run {
                None => std::fs::remove_file(at.join("owner.run"))?,
                Some("") => {}
                Some(run) => std::fs::write(at.join("owner.run"), run)?,
            }
            let owner = std::fs::File::options();
            let owner = owner.clone().write(true).open(at.join("owner.pid"))?;
            owner.set_modified(yi_tools::runs::now() - Duration::from_secs(365 * 24 * 3600))?;
        }
        let checks = [
            "2147483646-3",
            "2147483646-0-3",
            &format!("{}-3", owner::host(&dir)),
        ];
        for check in checks {
            std::fs::create_dir_all(root.join("checks").join(check))?;
        }
        let mut ended = sweep(&program, &dir);
        ended.sort();
        let gone = |name: &str| format!("box {name}");
        let old_check = "yi-check-2147483646-3";
        let check = "yi-check-2147483646-0-3";
        assert_eq!(ended, ["orphan", "reused", check, old_check].map(gone));
        let there = |name: &str| root.join(name).exists();
        assert_eq!(["orphan-1", "reused-1"].map(there), [false; 2]);
        assert_eq!(["older-1", "live-1"].map(there), [true; 2]);
        let checks = checks.map(|check| there(&format!("checks/{check}")));
        assert_eq!(checks, [false, false, true]);
        Ok(())
    }

    /// Dies with a box on another host forgotten when ssh could not reach that host once.
    #[test]
    fn a_remote_box_is_kept_in_mind_until_ssh_reached_it() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("remote")?;
        let (ssh, off) = (dir.join("ssh"), dir.join("off"));
        std::fs::write(&off, "")?;
        let script = format!(
            "#!/bin/sh\necho x >> '{0}.log'\nif [ -e '{1}' ]; then rm '{1}'; exit 255; fi\n",
            ssh.display(),
            off.display()
        );
        std::fs::write(&ssh, script)?;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
        let program = Program::at(fake(&dir)?.program.boxlite.ok_or("no boxlite")?, Some(ssh));
        let at = dir.join(".yi").join("place").join("far-1");
        std::fs::create_dir_all(&at)?;
        std::fs::write(at.join("remote"), "far.example\n.yi-place/far-1")?;
        std::fs::write(at.join("name"), "far")?;
        assert!(sweep(&program, &dir).is_empty());
        assert!(
            at.exists(),
            "what said where the box is went, and the box runs on"
        );
        assert_eq!(sweep(&program, &dir), ["box far"]);
        assert!(!at.exists());
        assert_eq!(std::fs::read_to_string(dir.join("ssh.log"))?, "x\nx\n");
        Ok(())
    }

    #[test]
    fn yolo_starts_a_wide_box_without_asking_and_ask_mode_with_no_asker_refuses() -> TestResult {
        let (events, _) = tokio::sync::broadcast::channel(8);
        for (mode, starts) in [
            (yi_permission::PermissionMode::Yolo, true),
            (yi_permission::PermissionMode::Ask, false),
        ] {
            let dir = scratch("yolo")?;
            let mut place = fake(&dir)?;
            place.broker = Some(Arc::new(PermissionBroker::new(
                mode,
                dir.clone(),
                Vec::new(),
                None,
                events.clone(),
            )));
            let up = place.up(&map(json!({"image": "alpine", "name": "wide"})));
            assert_eq!(up.is_ok(), starts, "{mode:?}: {up:?}");
            if starts {
                place.down(&map(json!({"box": "wide"})))?;
            }
        }
        Ok(())
    }

    fn live_boxlite() -> Option<Place> {
        let probe = yi_tools::host_command(PROGRAM, Path::new(".")).ok()?;
        drop(probe);
        let dir = scratch("live").ok()?;
        Some(Place::new(
            Program::default(),
            dir.clone(),
            &dir,
            None,
            Arc::new(|| None),
        ))
    }

    #[test]
    fn a_real_microvm_runs_a_command_moves_a_file_through_tmp_and_goes_away() -> TestResult {
        let Some(place) = live_boxlite() else {
            eprintln!("SKIP a_real_microvm: no boxlite on PATH; the VM path ran nowhere");
            return Ok(());
        };
        let up = place.up(&map(
            json!({"image": "alpine", "name": "yi-place-live", "network": false}),
        ));
        let up = match up {
            Ok(up) => up,
            Err(why) if why.contains("Hypervisor") || why.contains("virtualization") => {
                eprintln!("SKIP a_real_microvm: this host cannot start a VM: {why}");
                return Ok(());
            }
            Err(why) => return Err(why.into()),
        };
        assert_eq!(up.get("name"), Some(&json!("yi-place-live")));
        let ran = place.exec(&map(
            json!({"box": "yi-place-live", "argv": ["sh", "-c", "uname -s; id -u"]}),
        ))?;
        assert!(
            ran.get("output")
                .and_then(Value::as_str)
                .is_some_and(|out| out.starts_with("Linux")),
            "{ran:?}"
        );
        place.put(&map(
            json!({"box": "yi-place-live", "path": "/tmp/hello.txt", "content": "hi there"}),
        ))?;
        let got = place.get(&map(
            json!({"box": "yi-place-live", "path": "/tmp/hello.txt"}),
        ))?;
        assert_eq!(got.get("content"), Some(&json!("hi there")));
        let state = {
            let boxes = lock(&place.boxes)?;
            boxes
                .live
                .get("yi-place-live")
                .map(|live| live.dir.clone())
                .ok_or("not up")?
        };
        place.down(&map(json!({"box": "yi-place-live"})))?;
        assert!(!state.exists());
        let leftover = run(
            &place.program,
            &place.cwd,
            &["list".to_owned(), "--all".to_owned()],
            &[],
            CALL,
        )?;
        assert!(
            !leftover.output.contains("yi-place-live"),
            "{}",
            leftover.output
        );
        Ok(())
    }

    const FAKE_SSH: &str = r#"#!/bin/bash
printf '%s\x1f' "$@" >> "$0.log"
echo >> "$0.log"
for a in "$@"; do [ "$a" = "-N" ] && exec sleep 120; done
script="${@: -1}"
cd "$(dirname "$0")/rhome" && HOME="$PWD" exec sh -c "$script"
"#;

    #[test]
    fn a_box_on_a_configured_host_starts_over_ssh_with_its_key_on_stdin_and_goes_away_there()
    -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        configure_hosts(BTreeMap::from([(
            "build1".to_owned(),
            "me@build1".to_owned(),
        )]));
        let dir = scratch("remote")?;
        let bin = dir.join("rhome").join(".local").join("bin");
        std::fs::create_dir_all(&bin)?;
        let (remote_boxlite, ssh) = (bin.join("boxlite"), dir.join("ssh"));
        std::fs::write(&remote_boxlite, FAKE)?;
        std::fs::write(&ssh, FAKE_SSH)?;
        for file in [&remote_boxlite, &ssh] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))?;
        }
        let local = dir.join("boxlite");
        std::fs::write(&local, FAKE)?;
        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o755))?;
        let place = Place::new(
            Program::at(local, Some(ssh)),
            dir.clone(),
            &dir,
            None,
            Arc::new(|| None),
        );
        let refused = place.up(&map(
            json!({"image": "alpine", "name": "far", "on": "build1", "network": false}),
        ));
        assert!(refused.is_err_and(
            |why| why.contains("another machine") && why.contains("needs a person's yes")
        ));
        let wide = place.up(&map(
            json!({"image": "alpine", "name": "far", "on": "nowhere", "network": false}),
        ));
        assert!(wide.is_err_and(|why| why.contains("no host named \"nowhere\"")));
        let mut yolo = place.clone();
        yolo.broker = Some(Arc::new(PermissionBroker::new(
            yi_permission::PermissionMode::Yolo,
            dir.clone(),
            Vec::new(),
            None,
            tokio::sync::broadcast::channel(8).0,
        )));
        let lane = yolo.up(&map(json!({"image": "alpine", "name": "far", "on": "build1", "network": false, "lane": true})));
        assert!(lane.is_err_and(|why| why.contains("cannot see")));
        yolo.up(&map(
            json!({"image": "alpine", "name": "far", "on": "build1", "network": false}),
        ))?;
        let ssh_calls: Vec<Vec<String>> = std::fs::read_to_string(dir.join("ssh.log"))?
            .lines()
            .map(|line| {
                line.split('\x1f')
                    .filter(|w| !w.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .collect();
        assert!(
            ssh_calls
                .iter()
                .all(|call| call.iter().any(|w| w == "me@build1")),
            "{ssh_calls:?}"
        );
        assert!(
            ssh_calls.iter().any(|call| call.iter().any(|w| w == "-N")
                && call
                    .iter()
                    .any(|w| w.starts_with("127.0.0.1:") && w.contains(":127.0.0.1:"))),
            "no port forward: {ssh_calls:?}"
        );
        let key = lock(&yolo.boxes)?
            .live
            .get("far")
            .map(|live| live.key.clone())
            .ok_or("not up")?;
        assert!(
            !ssh_calls.iter().flatten().any(|word| word.contains(&key)),
            "the key is on an ssh command line"
        );
        let until = Instant::now() + Duration::from_secs(10);
        let mut remote_calls = String::new();
        while Instant::now() < until && !remote_calls.contains("serve") {
            std::thread::sleep(Duration::from_millis(50));
            remote_calls = std::fs::read_to_string(bin.join("boxlite.log")).unwrap_or_default();
        }
        assert!(
            remote_calls.contains("run") && remote_calls.contains("serve"),
            "{remote_calls}"
        );
        let exec = yolo.exec(&map(json!({"box": "far", "argv": ["echo", "hi"]})))?;
        assert_eq!(exec.get("exit_code"), Some(&json!(0)));
        let rdir = std::fs::read_dir(dir.join("rhome").join(".yi-place"))?.count();
        assert_eq!(rdir, 1, "the box has a state directory over there");
        yolo.down(&map(json!({"box": "far"})))?;
        let left = std::fs::read_dir(dir.join("rhome").join(".yi-place"))
            .map_or(0, |entries| entries.count());
        assert_eq!(left, 0, "the remote state directory is left");
        assert!(
            std::fs::read_to_string(bin.join("boxlite.log"))?.contains("rm"),
            "the remote box was not removed"
        );
        Ok(())
    }
}
