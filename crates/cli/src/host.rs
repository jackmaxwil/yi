//! `yi daemon send|status|upgrade|remove`: a daemon placed on a machine over the user's own
//! ssh, as a user service running `~/.local/bin/yi serve`; nothing but the executable is copied.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::json;
use yi_types::config::HostConfig;

const VERSION: &str = env!("ARCHITECTURE_VERSION");
const USAGE: &str = "usage: yi daemon send <user@host> --name <name> [--binary <path>] | yi daemon upgrade <name> [--binary <path>] | yi daemon status|remove|checkout <name>";

/// The installed binary is written beside itself and renamed, so a reader never runs half a file.
const INSTALL: &str = r#"set -e
d="$HOME/.local/bin"; mkdir -p "$d"; t="$d/.yi.new.$$"
cat > "$t"; chmod 755 "$t"; mv -f "$t" "$d/yi"
"$d/yi" --version"#;

/// Ahead of [`UNIT`], to write the file again with the word it was written with.
const AS_WRITTEN: &str = r#"grep -qs -- --relay "$HOME/.config/systemd/user/yi.service" "$HOME/Library/LaunchAgents/yi.daemon.plist" && set -- --relay
p="$HOME/Library/LaunchAgents/yi.daemon.plist"; before="$(cksum "$p" 2>/dev/null)""#;

/// Behind it: launchd reads a file once, when it is loaded; systemd was told to read it again.
const IF_STALE: &str = r#"
p="$HOME/Library/LaunchAgents/yi.daemon.plist"
[ "$before" = "$(cksum "$p" 2>/dev/null)" ] || echo stale"#;

/// `$1` is a word more for `yi serve`: `--relay` from yi-host, nothing from `send`. Incident: a
/// cell killed for its memory stopped the whole service, which is systemd's default `OOMPolicy`.
const UNIT: &str = r#"set -e
case "$(uname -s)" in
Linux)
  u="$HOME/.config/systemd/user"; mkdir -p "$u"
  printf '%s\n' '[Unit]' 'Description=Yi session daemon' '[Service]' \
    'ExecStart=%h/.local/bin/yi serve'"${1:+ $1}" 'Restart=on-failure' \
    'OOMPolicy=continue' 'KillMode=mixed' '[Install]' 'WantedBy=default.target' \
    > "$u/yi.service"
  systemctl --user daemon-reload ;;
Darwin)
  a="$HOME/Library/LaunchAgents"; mkdir -p "$a"; p="$a/yi.daemon.plist"
  printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' '<plist version="1.0"><dict>' \
    '<key>Label</key><string>yi.daemon</string><key>ProgramArguments</key><array>' \
    "<string>$HOME/.local/bin/yi</string>" "<string>serve</string>${1:+<string>$1</string>}</array>" \
    '<key>RunAtLoad</key><true/>' \
    '<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict></dict></plist>' > "$p" ;;
esac"#;

/// A clean stop leaves launchd's service loaded with nothing running, so its process is asked for.
const START: &str = r#"set -e
case "$(uname -s)" in
Linux)
  systemctl --user enable --now yi.service
  [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" = yes ] \
    || loginctl enable-linger >/dev/null 2>&1 || true ;;
Darwin)
  p="$HOME/Library/LaunchAgents/yi.daemon.plist"; u="$(id -u)"
  if ! launchctl list yi.daemon >/dev/null 2>&1; then
    launchctl bootstrap "gui/$u" "$p" 2>/dev/null || launchctl bootstrap "user/$u" "$p"
  elif ! launchctl list yi.daemon | grep -q '"PID"'; then
    launchctl kickstart "gui/$u/yi.daemon" 2>/dev/null || launchctl kickstart "user/$u/yi.daemon"
  fi
  n=0; until launchctl list yi.daemon 2>/dev/null | grep -q '"PID"' || [ "$n" -ge 20 ]; do sleep 0.25; n=$((n+1)); done ;;
esac"#;

/// The service first, so nothing starts the old daemon again under its old words; launchd refuses
/// a bootstrap over a service that is still ending, so this waits until it is gone.
const STOP: &str = r#"case "$(uname -s)" in
Linux) systemctl --user stop yi.service >/dev/null 2>&1 || true ;;
Darwin) u="$(id -u)"
  launchctl bootout "gui/$u/yi.daemon" 2>/dev/null || launchctl bootout "user/$u/yi.daemon" 2>/dev/null || true
  n=0; while launchctl list yi.daemon >/dev/null 2>&1 && [ "$n" -lt 50 ]; do sleep 0.5; n=$((n+1)); done ;;
esac"#;

const PROBE: &str = r#"echo "os=$(uname -s)"; echo "arch=$(uname -m)"; echo "user=$(id -un)"
v=$("$HOME/.local/bin/yi" --version 2>/dev/null) && echo "yi=$v"
case "$(uname -s)" in
Linux) echo "service=$(systemctl --user is-active yi.service 2>/dev/null)"
  echo "linger=$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" ;;
Darwin) launchctl list yi.daemon 2>/dev/null | grep -q '"PID"' && echo service=active ;;
esac
p="$HOME/.yi/toolchain.pid"
if [ -f "$p" ] && kill -0 "$(cat "$p")" 2>/dev/null; then echo toolchain=building
elif [ -s "$HOME/.yi/toolchain.log" ]; then echo "toolchain=$(tail -n 1 "$HOME/.yi/toolchain.log")"; fi"#;

/// `doctor --fix` builds the kernel venv; it outlives this connection, so its output goes to a
/// file `status` reads.
const TOOLCHAIN: &str = r#"mkdir -p "$HOME/.yi"
nohup "$HOME/.local/bin/yi" doctor --fix </dev/null >"$HOME/.yi/toolchain.log" 2>&1 &
echo $! > "$HOME/.yi/toolchain.pid""#;

/// The file the server runs was replaced by rename, so it is stale: `worker replace` hands it over
/// now, or names the busy roots it waits on and moves by itself once they finish.
const HANDOVER: &str = r#""$HOME/.local/bin/yi" worker replace --if-running"#;

/// Session files and boxes are the user's work on that machine: listed, never touched.
const REMOVE: &str = r#"case "$(uname -s)" in
Linux) systemctl --user disable --now yi.service >/dev/null 2>&1 || true
  rm -f "$HOME/.config/systemd/user/yi.service"; systemctl --user daemon-reload || true ;;
Darwin) launchctl bootout "gui/$(id -u)/yi.daemon" 2>/dev/null \
    || launchctl bootout "user/$(id -u)/yi.daemon" 2>/dev/null || true
  rm -f "$HOME/Library/LaunchAgents/yi.daemon.plist" ;;
esac
[ -d "$HOME/.yi/sessions" ] && find "$HOME/.yi/sessions" -type f -name '*.jsonl' | sed 's/^/session /'
[ -d "$HOME/.yi/place" ] && ls -1 "$HOME/.yi/place" | sed 's/^/box /'
exit 0"#;

/// The host clones the bundle on its stdin, the branch and `origin/main` and nothing else, keeps
/// `origin`'s URL with no credential, and records the clone under the laptop's workspace id.
const CHECKOUT: &str = r#"set -e
d="$HOME/yi-work/$1"
if [ -e "$d" ]; then echo "exists=$d"; exit 0; fi
b="$(mktemp)"; trap 'rm -f "$b"' EXIT; cat > "$b"
git init -q "$d"; cd "$d"
git fetch -q "$b" "refs/heads/$2:refs/heads/$2" "refs/remotes/origin/main:refs/remotes/origin/main"
git checkout -q "$2"
[ -z "$3" ] || git remote add origin "$3"
"$HOME/.local/bin/yi" bind local "$4" >/dev/null
echo "path=$d""#;

pub(crate) fn early() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().map(String::as_str) != Some("daemon") || pairing(&words[1..]) {
        return;
    }
    let code = match run(&words[1..]) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    };
    std::process::exit(code);
}

/// `daemon pair [code]`, `daemon unpair <name>` and `daemon status` with no machine named are this
/// host's own daemon, asked over its socket once the flags are read; the rest are ssh's.
fn pairing(words: &[String]) -> bool {
    let (mut bare, mut words) = (Vec::new(), words.iter());
    while let Some(word) = words.next() {
        match word.as_str() {
            "--socket" => drop(words.next()),
            word => bare.push(word),
        }
    }
    matches!(
        bare.as_slice(),
        ["pair"] | ["pair", "code"] | ["unpair", _] | ["status"]
    )
}

fn run(words: &[String]) -> Result<i32, String> {
    let mut name = None;
    let mut binary = None;
    let mut rest = Vec::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--name" => name = words.next().cloned(),
            "--binary" => binary = words.next().cloned(),
            _ => rest.push(word.as_str()),
        }
    }
    match (rest.as_slice(), name) {
        (["send", dest], Some(name)) => send(dest, &name, binary.as_deref()),
        (["status", name], None) => status(name),
        (["upgrade", name], None) => upgrade(name, binary.as_deref()),
        (["remove", name], None) => remove(name),
        (["checkout", name], None) => {
            let (dest, _) = placed(name)?;
            let cwd = std::env::current_dir().map_err(|error| format!("cwd: {error}"))?;
            give_checkout(&dest, name, &top_level(&cwd)?)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(2)
        }
    }
}

/// yi-host's half: `send`'s own service, on this machine and with `--relay`. The daemon already
/// here is stopped first, since a second one exits beside it and it may dial no relay.
pub(crate) fn restart_here(socket: &Path) -> Result<String, String> {
    here(STOP, "")?;
    if crate::ps::reachable(socket) && crate::kill::stop_daemon(socket, false) != 0 {
        return Err("the daemon already running here did not stop".to_owned());
    }
    here(UNIT, "--relay")?;
    here(START, "")?;
    let probe = read_probe("this machine", &here(PROBE, "")?, String::new())?;
    if !probe.service {
        return Err("the user service is not running".to_owned());
    }
    Ok(service_line(&probe))
}

#[expect(
    clippy::disallowed_methods,
    reason = "yi-host runs send's own service scripts, as the user, on this machine"
)]
fn here(script: &str, word: &str) -> Result<String, String> {
    let output = Command::new("sh")
        .args(["-c", script, "yi-host", word])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("sh: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(said.trim().lines().last().unwrap_or("failed").to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

struct Probe {
    os: String,
    arch: String,
    user: String,
    host_key: String,
    yi: Option<String>,
    service: bool,
    linger: Option<bool>,
    toolchain: Option<String>,
}

impl Probe {
    fn triple(&self) -> Result<&'static str, String> {
        match (self.os.as_str(), self.arch.as_str()) {
            ("Linux", "x86_64") => Ok("x86_64-unknown-linux-musl"),
            ("Linux", "aarch64" | "arm64") => Ok("aarch64-unknown-linux-musl"),
            ("Darwin", "arm64") => Ok("aarch64-apple-darwin"),
            (os, arch) => Err(format!("Yi ships no release for {os} on {arch}")),
        }
    }

    fn same(&self, host: &HostConfig) -> bool {
        host.host_key.as_deref() == Some(self.host_key.as_str())
            && host.remote_user.as_deref() == Some(self.user.as_str())
    }
}

fn send(dest: &str, name: &str, binary: Option<&str>) -> Result<i32, String> {
    if dest.starts_with('-') || name.is_empty() || name == "local" || name.contains('.') {
        return Err(format!(
            "`{dest}` --name `{name}`: a destination never starts with `-`, and a name is not empty, `local` or dotted"
        ));
    }
    let home = crate::home();
    let hosts = hosts(home)?;
    let probe = probe(dest)?;
    row("Connect over SSH", "ready");
    row("Check the host key", &format!("known ({})", probe.host_key));
    if let Some((placed, _)) = hosts.iter().find(|(_, host)| probe.same(host)) {
        report(placed, &probe);
        println!(
            "{placed} is this machine as {}; nothing changed",
            probe.user
        );
        return Ok(0);
    }
    if let Some(taken) = hosts.get(name) {
        return Err(format!(
            "host {name} is {} as {}, and {dest} is {} as {}: a different machine; `yi daemon remove {name}` first, or pick another --name",
            taken.host_key.as_deref().unwrap_or("an unrecorded key"),
            taken.remote_user.as_deref().unwrap_or("an unrecorded user"),
            probe.host_key,
            probe.user
        ));
    }
    install(dest, &sendable(binary, &probe)?, binary.is_none())?;
    probe_service(dest, &probe)?;
    let value = json!({"ssh": dest, "hostKey": probe.host_key, "remoteUser": probe.user});
    let saved = yi_runtime::settings::write(home, &[(vec!["hosts", name], value)])?;
    row(
        "Record host",
        &format!("{name} saved to {}", saved.display()),
    );
    match ssh(dest, TOOLCHAIN, None, false) {
        Ok(_) => row(
            "Python for cells",
            &format!("building in the background (yi daemon status {name})"),
        ),
        Err(error) => row("Python for cells", &format!("not started: {error}")),
    }
    offer(dest, name)
}

/// Both questions default to no, and a run with no terminal or outside git asks neither.
fn offer(dest: &str, name: &str) -> Result<i32, String> {
    use std::io::IsTerminal;
    let cwd = std::env::current_dir().map_err(|error| format!("cwd: {error}"))?;
    let (true, Ok(top)) = (std::io::stdin().is_terminal(), top_level(&cwd)) else {
        return Ok(0);
    };
    if !asked(&format!("Use {name} as the home for this checkout? [y/N] "))? {
        return Ok(0);
    }
    let home = yi_types::workspace::Home::Host(name.to_owned());
    let checkout = yi_runtime::workspace::Checkout::Git(top.clone());
    yi_runtime::workspace::bind(&checkout, home, &crate::home().join(".yi"))?;
    let base = top
        .file_name()
        .map(|base| base.to_string_lossy())
        .unwrap_or_default();
    let question = format!(
        "{name} has no checkout for this workspace.\nCreate one at ~/yi-work/{base} from your local repository? [y/N] "
    );
    if asked(&question)? {
        return give_checkout(dest, name, &top);
    }
    Ok(0)
}

fn asked(question: &str) -> Result<bool, String> {
    print!("{question}");
    let mut answer = String::new();
    std::io::stdout()
        .flush()
        .and_then(|()| std::io::stdin().read_line(&mut answer))
        .map_err(|error| format!("stdin: {error}"))?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// The host needs no forge access or credential: it clones a bundle of this checkout, and work
/// comes back over the same ssh with `git fetch <name> <branch>`.
fn give_checkout(dest: &str, name: &str, top: &Path) -> Result<i32, String> {
    let branch = git(top, &["symbolic-ref", "--short", "HEAD"])
        .map_err(|_| "a detached HEAD has no branch to send; switch to one first".to_owned())?;
    git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/remotes/origin/main",
        ],
    )
    .map_err(|_| "this checkout has no origin/main to send; `git fetch origin` first".to_owned())?;
    let origin =
        git(top, &["remote", "get-url", "origin"]).map_or_else(|_| String::new(), |url| bare(&url));
    let base = top
        .file_name()
        .and_then(|base| base.to_str())
        .ok_or("the checkout's folder name is not UTF-8")?;
    let id = yi_runtime::workspace::Checkout::Git(top.to_path_buf()).mint()?;
    let bundle = git_bytes(
        top,
        &["bundle", "create", "-", &branch, "refs/remotes/origin/main"],
    )?;
    let words = [CHECKOUT, "yi", base, &branch, &origin, id.as_str()].map(quote);
    let said = ssh(
        dest,
        &format!("sh -c {}", words.join(" ")),
        Some(&bundle),
        false,
    )?;
    let field = |key: &str| {
        said.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::to_owned)
    };
    if let Some(path) = field("exists=") {
        println!("{name} already has {path}; nothing sent");
        return Ok(0);
    }
    let path = field("path=").ok_or("the host named no checkout")?;
    row(
        "Send the checkout",
        &format!("{branch} and origin/main to {name}:{path}"),
    );
    let far = format!("{dest}:yi-work/{base}");
    if yi_runtime::workspace::add_remote(top, name, &far).is_ok() {
        row("Fetch work back", &format!("git fetch {name} <branch>"));
    }
    let changed = git(top, &["status", "--porcelain"])?;
    let changed: Vec<&str> = changed.lines().filter_map(|line| line.get(3..)).collect();
    if !changed.is_empty() {
        println!(
            "{name} does not have {} changed file(s) here, not sent: {}",
            changed.len(),
            changed.join(", ")
        );
    }
    Ok(0)
}

fn top_level(cwd: &Path) -> Result<std::path::PathBuf, String> {
    git(cwd, &["rev-parse", "--show-toplevel"]).map(std::path::PathBuf::from)
}

/// `https://user:token@host/x` becomes `https://host/x`: the host gets the address, never the key.
fn bare(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    match rest.split_once('/') {
        Some((auth, path)) => {
            let host = auth.rsplit_once('@').map_or(auth, |(_, host)| host);
            format!("{scheme}://{host}/{path}")
        }
        None => url.to_owned(),
    }
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_bytes(dir, args)?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the checkout is the user's own git repository, read and bundled with their git"
)]
fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    yi_runtime::workspace::allowed(args)?;
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {}: {}", args.join(" "), said.trim()));
    }
    Ok(output.stdout)
}

fn sendable(binary: Option<&str>, probe: &Probe) -> Result<Vec<u8>, String> {
    match binary {
        Some(path) => std::fs::read(path).map_err(|error| format!("--binary {path}: {error}")),
        None if crate::update::runs_installed() => {
            crate::update::release_binary(VERSION, probe.triple()?)
        }
        None => Err(
            "this yi is a development build, not a release; `--binary <path>` sends a build explicitly"
                .to_owned(),
        ),
    }
}

fn install(dest: &str, bytes: &[u8], release: bool) -> Result<(), String> {
    let said = ssh(dest, INSTALL, Some(bytes), false)?;
    let ran = said.trim();
    let want = format!("yi {VERSION}");
    if release && ran != want {
        return Err(format!("the installed yi says `{ran}`, not `{want}`"));
    }
    row("Install Yi", &format!("{ran} at ~/.local/bin/yi"));
    Ok(())
}

/// The check runs on a second connection, so a service that died with the first one shows.
fn probe_service(dest: &str, first: &Probe) -> Result<(), String> {
    ssh(dest, UNIT, None, false)?;
    ssh(dest, START, None, false)?;
    let after = probe(dest)?;
    if after.host_key != first.host_key {
        return Err(format!(
            "{dest} answered with host key {} after {}",
            after.host_key, first.host_key
        ));
    }
    row("Start the user service", &service_line(&after));
    if !after.service {
        return Err(format!(
            "the user service on {dest} is not running; `systemctl --user status yi.service` (Linux) or `launchctl print gui/$(id -u)/yi.daemon` (macOS) there says why"
        ));
    }
    Ok(())
}

fn status(name: &str) -> Result<i32, String> {
    let (_, probe) = placed(name)?;
    report(name, &probe);
    Ok(i32::from(!probe.service))
}

fn upgrade(name: &str, binary: Option<&str>) -> Result<i32, String> {
    let (dest, probe) = placed(name)?;
    if binary.is_none() && probe.service && probe.yi == Some(format!("yi {VERSION}")) {
        report(name, &probe);
        println!("{name} already runs yi {VERSION}; nothing changed");
        return Ok(0);
    }
    install(&dest, &sendable(binary, &probe)?, binary.is_none())?;
    if !probe.service {
        probe_service(&dest, &probe)?;
        return Ok(0);
    }
    let said = ssh(&dest, HANDOVER, None, false)?;
    for (n, line) in said.lines().enumerate() {
        row(if n == 0 { "Hand over" } else { "" }, line.trim());
    }
    row("Service file", &refresh(&dest)?);
    Ok(0)
}

/// Writes the service file as this yi has it. Loading it again on a Mac stops the daemon, so that
/// is done only while nothing is owed there; until then the old file's words hold.
fn refresh(dest: &str) -> Result<String, String> {
    let script = format!("{AS_WRITTEN}\n{UNIT}{IF_STALE}");
    if ssh(dest, &script, None, false)?.trim() != "stale" {
        // A server older than the watcher left as it handed over, and systemd ended the new one
        // with it. Nothing happens where the service runs.
        ssh(dest, START, None, false)?;
        return Ok("current".to_owned());
    }
    let status = ssh(dest, r#""$HOME/.local/bin/yi" ps --json"#, None, false)?;
    match owed_there(&status) {
        Some(owed) => Ok(format!(
            "written; read when that Mac next logs in, as {owed}"
        )),
        None => {
            ssh(dest, STOP, None, false)?;
            ssh(dest, START, None, false)?;
            Ok("written and loaded".to_owned())
        }
    }
}

/// What keeps the daemon whose `yi ps --json` this is from a restart; a status that does not say
/// counts.
fn owed_there(status: &str) -> Option<String> {
    let status: serde_json::Value = serde_json::from_str(status).unwrap_or_default();
    let owes = status
        .pointer("/daemon/keeps")
        .and_then(|keeps| keeps.as_array());
    match owes.map(Vec::as_slice) {
        Some([]) => None,
        Some([first, ..]) => Some(format!("it has work: {}", first.as_str().unwrap_or("?"))),
        None => Some("its daemon does not say what it has to do".to_owned()),
    }
}

fn remove(name: &str) -> Result<i32, String> {
    let (dest, _) = placed(name)?;
    let left = ssh(&dest, REMOVE, None, false)?;
    row("Stop the user service", "stopped and removed");
    let forgot = yi_runtime::settings::write(crate::home(), &[(vec!["hosts", name], json!(null))])?;
    row(
        "Forget host",
        &format!("{name} removed from {}", forgot.display()),
    );
    let left: Vec<&str> = left.lines().filter(|line| !line.is_empty()).collect();
    println!(
        "left on {dest}, none deleted: {} session file(s) and box(es)",
        left.len()
    );
    for kept in left {
        println!("  {kept}");
    }
    Ok(0)
}

/// The recorded host, asked nothing past the probe unless it is still the machine `send` placed.
fn placed(name: &str) -> Result<(String, Probe), String> {
    let hosts = hosts(crate::home())?;
    let host = hosts.get(name).ok_or_else(|| {
        format!(
            "no host {name} in config.json; `yi daemon send <user@host> --name {name}` places one"
        )
    })?;
    let dest = host
        .ssh
        .as_deref()
        .ok_or_else(|| format!("hosts.{name} names no ssh destination"))?;
    let probe = probe(dest)?;
    if !probe.same(host) {
        return Err(format!(
            "{dest} is now {} as {}, not the machine recorded as {name}; nothing was asked of it",
            probe.host_key, probe.user
        ));
    }
    Ok((dest.to_owned(), probe))
}

fn report(name: &str, probe: &Probe) {
    let installed = match &probe.yi {
        Some(found) if found == &format!("yi {VERSION}") => found.clone(),
        Some(found) => format!("{found}; `yi daemon upgrade {name}` installs yi {VERSION}"),
        None => "absent".to_owned(),
    };
    row("Installed", &installed);
    row("User service", &service_line(probe));
    if let Some(toolchain) = &probe.toolchain {
        row("Python for cells", toolchain);
    }
}

fn service_line(probe: &Probe) -> String {
    match (probe.service, probe.os.as_str(), probe.linger) {
        (false, ..) => "not running".to_owned(),
        (true, "Linux", Some(true)) => "running, survives logout".to_owned(),
        (true, "Linux", _) => format!(
            "running, stops at logout; `sudo loginctl enable-linger {}` keeps it (needs root; Yi does not run it)",
            probe.user
        ),
        (true, ..) => format!("running while {} is logged in", probe.user),
    }
}

fn row(step: &str, said: &str) {
    println!("{step:<26}{said}");
}

fn hosts(home: &Path) -> Result<std::collections::BTreeMap<String, HostConfig>, String> {
    let (config, _) = crate::user_config::read_config(home)?;
    Ok(config.hosts.unwrap_or_default())
}

fn probe(dest: &str) -> Result<Probe, String> {
    let (said, key) = ssh_keyed(dest, PROBE)?;
    read_probe(dest, &said, key)
}

fn read_probe(dest: &str, said: &str, key: String) -> Result<Probe, String> {
    let field = |name: &str| {
        said.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .map(str::to_owned)
    };
    let need = |name: &str| field(name).ok_or_else(|| format!("{dest} did not say its {name}"));
    Ok(Probe {
        os: need("os")?,
        arch: need("arch")?,
        user: need("user")?,
        host_key: key,
        yi: field("yi"),
        service: field("service").as_deref() == Some("active"),
        linger: field("linger").map(|said| said == "yes"),
        toolchain: field("toolchain"),
    })
}

/// `-v` makes ssh print the key the server presented, so the identity recorded is the one this
/// very connection was checked against, and an unknown key is shown before anything runs.
fn ssh_keyed(dest: &str, script: &str) -> Result<(String, String), String> {
    let output = spawn(dest, script, None, true)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let key = stderr
        .lines()
        .find_map(|line| {
            line.split_once("Server host key: ")?
                .1
                .split_whitespace()
                .nth(1)
        })
        .map(str::to_owned);
    if !output.status.success() {
        return Err(refusal(dest, &stderr, key.as_deref()));
    }
    let key = key.ok_or_else(|| format!("ssh to {dest} named no host key"))?;
    Ok((String::from_utf8_lossy(&output.stdout).into_owned(), key))
}

fn ssh(dest: &str, script: &str, stdin: Option<&[u8]>, verbose: bool) -> Result<String, String> {
    let output = spawn(dest, script, stdin, verbose)?;
    if !output.status.success() {
        return Err(refusal(
            dest,
            &String::from_utf8_lossy(&output.stderr),
            None,
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn refusal(dest: &str, stderr: &str, key: Option<&str>) -> String {
    let key = key.unwrap_or("an unseen key");
    if stderr.contains("IDENTIFICATION HAS CHANGED") {
        return format!(
            "{dest} now presents host key {key}, not the one your known_hosts holds; nothing was sent"
        );
    }
    if stderr.contains("Host key verification failed") {
        return format!(
            "{dest} presents host key {key}, which your known_hosts does not hold; check it, run `ssh {dest}` once to accept it, then send again"
        );
    }
    let said: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.starts_with("debug") && !line.trim().is_empty())
        .collect();
    format!("ssh {dest}: {}", said.last().unwrap_or(&"failed"))
}

/// Agent and X11 forwarding are off and every forward cleared, so the laptop lends the host
/// nothing for the length of the connection.
#[expect(
    clippy::disallowed_methods,
    reason = "the user's own ssh is the transport and the trust; Yi passes BatchMode and nothing looser"
)]
fn spawn(
    dest: &str,
    script: &str,
    stdin: Option<&[u8]>,
    verbose: bool,
) -> Result<std::process::Output, String> {
    let mut command = Command::new("ssh");
    if verbose {
        command.arg("-v");
    }
    command
        .args([
            "-a",
            "-x",
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ClearAllForwardings=yes",
        ])
        .args(["-o", "ConnectTimeout=20", dest, script])
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("ssh: {error}"))?;
    let wrote = match (stdin, child.stdin.take()) {
        (Some(bytes), Some(mut pipe)) => pipe.write_all(bytes),
        _ => Ok(()),
    };
    let output = child
        .wait_with_output()
        .map_err(|error| format!("ssh {dest}: {error}"))?;
    match wrote {
        Err(error) if output.status.success() => Err(format!("ssh {dest}: {error}")),
        _ => Ok(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a Mac's service that starts a daemon every ten seconds for good beside the one
    /// that took over, with one that starts again what a person stopped, or with one that failed
    /// left down. The script runs in a home of its own, so no real service is touched.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the script under test is sh's, and plutil reads what launchd would"
    )]
    fn a_service_starts_again_only_after_a_failure() -> Result<(), Box<dyn std::error::Error>> {
        let home = crate::plan::scratch::Scratch::new("yi-unit")?;
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin)?;
        let run = |os: &str, script: &str| -> Result<String, Box<dyn std::error::Error>> {
            for (tool, says) in [("uname", os), ("systemctl", ""), ("launchctl", "")] {
                let at = bin.join(tool);
                std::fs::write(&at, format!("#!/bin/sh\necho {says}\n"))?;
                let all = std::os::unix::fs::PermissionsExt::from_mode(0o755);
                std::fs::set_permissions(&at, all)?;
            }
            let out = Command::new("/bin/sh")
                .args(["-c", script, "yi-host", "--relay"])
                .env("HOME", &*home)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .output()?;
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        let plist = home.join("Library/LaunchAgents/yi.daemon.plist");
        run("Darwin", UNIT)?;
        let text = std::fs::read_to_string(&plist)?;
        let kept = "<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>";
        assert!(text.contains(kept), "{text}");
        if Path::new("/usr/bin/plutil").exists() {
            let lint = Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(&plist)
                .output()?;
            assert!(
                lint.status.success(),
                "{}",
                String::from_utf8_lossy(&lint.stdout)
            );
        }
        let again = format!("{AS_WRITTEN}\n{UNIT}{IF_STALE}");
        assert_eq!(run("Darwin", &again)?, "", "nothing changed");
        std::fs::write(&plist, text.replace(kept, "<key>KeepAlive</key><true/>"))?;
        assert_eq!(run("Darwin", &again)?, "stale");
        assert_eq!(
            std::fs::read_to_string(&plist)?,
            text,
            "its relay word was lost"
        );
        run("Linux", UNIT)?;
        let unit = std::fs::read_to_string(home.join(".config/systemd/user/yi.service"))?;
        for word in ["serve --relay", "Restart=on-failure", "KillMode=mixed"] {
            assert!(unit.contains(word), "{word}: {unit}");
        }
        for (status, owed) in [
            (r#"{"daemon": {"keeps": []}}"#, false),
            (r#"{"daemon": {"keeps": ["1 connected client(s)"]}}"#, true),
            (r#"{"daemon": {"pid": 1}}"#, true),
            ("", true),
        ] {
            assert_eq!(owed_there(status).is_some(), owed, "{status}");
        }
        Ok(())
    }
}
